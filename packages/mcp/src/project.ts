// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The project an MCP client works on: models, plates and settings, held in
// memory by the server. mimir's skills (orient, arrange, cut, slice,
// estimate) read and change it through the PilotProject interface.
import { extruderOf, filamentMap, nozzleKind, nozzleName, nozzleSizes, paintedFilaments, seededMapConfig } from './object-nozzle'
import type { HeightRange, MeshPart, PilotMachine, Plate, PlateObject, PrintConfig, SettingValue, VolumeRole } from '@slicerx/contracts'
import { rotationMatrix, type ArrangedObject, type MovedCopies, type ObjectPlan, type PilotProject, type PlatesLeftOff, type ProjectObject, type ProjectPlate, type ProjectVolume as PilotVolume, type VolumeShape, type VolumeSpec } from '@slicerx/pilot'
import type { EngineCall } from '@slicerx/cad-history'
import type { DataStore } from './data'
import type { ProfileCatalog, ProfileDetail } from './profiles'
import { isGcodeKey, SHIPPED_GCODE_SOURCES, slicePrinter } from './config'
import { autoHotends, hotendCount, hotendMapProblem } from '@slicerx/settings/hotends'
import { printerProfile } from '@slicerx/settings'
import { hotendReadback } from './slicer'
import { ToolInputError } from './models'
import { defaultConfig, sameValue, toSchemaValue } from './settings'
import { positionsFromParts, type NodeSlicerHost } from './slicerhost'
import { plateCheckOutput, type PlateCheckOutput } from './collide'
import { areaOrigin } from '@slicerx/threemf/area'
import { defaultFilament, filamentColor, filamentType, listFilaments, MAX_FILAMENTS, type FilamentSetup, type ProjectFilament } from './filaments'
import { marginText, objectPrintMargins } from '@slicerx/settings/print-margins'
import { encodeMixes, leftOnMix, MIX_KEY, mixColor, mixProblem, nextMixId, type MixedFilament } from '@slicerx/settings/mixed'
import { byObjectPlan, byObjectReadback, objectGetsSupport, overRod, placedShape, type ByObjectReadback } from '@slicerx/settings/by-object'
import { bedArea, boxRows, describeBed, EDGE_MM, GAP_MM, pastRim, roundRows, type BedArea, type Foot } from './bed'
import { boxPositions, cylinderPositions, spherePositions, splitBodies } from './mesh'
import { boxFillCount, boxInLanes, boxPlate, fillCount, nestInLanes, nestPlate, plateTools, turnedLinear, turnedObject, type FootprintCache, type NestObject } from './plate-nest'

/** A volume of an object, in the object's own (as modeled) coordinates: a cut, a support region or a settings modifier. */
export interface ProjectVolume {
  id: string
  name: string
  role: VolumeRole
  meshId: string
  /** What it is, for the read-back: `box 10 x 10 x 5 mm at [x, y, z]` and the like. */
  shape: string
  /** For a modifier: the settings inside it. */
  settings?: Record<string, SettingValue>
}

/** Settings for a band of heights, mm above the bed, for every object or the ones named. */
export interface ProjectHeightRange {
  zFromMm: number
  zToMm: number
  settings: Record<string, SettingValue>
  /** Project object ids; absent for every object. */
  objects?: string[]
}

interface Entry {
  obj: ProjectObject
  meshId?: string
  /** Rotation in degrees about X, then Y, then Z, applied before the object is placed. */
  rotate?: [number, number, number]
  /** Parts the object was loaded with: the bodies of a file kept as one object (1 for a plain model). */
  parts?: number
  /** Scale per axis in the object's own coordinates, applied before the rotation. 1 is as modeled. */
  scale?: [number, number, number]
  /** Center of the footprint on the bed, mm in bed coordinates, when a client placed it; otherwise it goes in the rows. */
  position?: [number, number]
  /** The object's own settings, over the project's and the plate's. */
  settings?: Record<string, SettingValue>
  volumes?: ProjectVolume[]
  /** The filament every part prints with, when a client picked one (slicerx_project_object_nozzle); else each part's own. */
  filament?: number
  /** Locked, as Lock does in the app: it is not moved, turned, scaled, cut or taken to another plate until unlocked. */
  locked?: true
  /** Left out of the print, as in the app: it keeps its place on the plate, and the slice leaves it out. */
  printable?: false
}

/** Where an arranged copy goes: its move in X and Y, bed coordinates, and its turn about Z in degrees after its rotation. */
type Spot = [number, number, number]

/** Where a copy sits now: its move in X and Y and its turn, and whether its footprint is on the bed. */
interface Sitting {
  at: Spot
  onBed: boolean
}

/** The gap a copy that duplicate places around others keeps, mm: the same as slicerx_arrange's default. */
const DUPLICATE_GAP_MM = 6

/** The most copies one fill of the bed adds, and the most copies of one object a plate holds after it, as in the app. */
const FILL_MAX = 100
const FILL_LIMIT = 200

/** Where one copy sits on its plate. */
export interface Placement {
  /** The plate object id the slice uses: `<object id>-<copy>`. */
  id: string
  objectId: string
  copy: number
  /** Center of its footprint, mm in bed coordinates. */
  centerMm: [number, number]
  /** Size as placed (rotation and scale applied), mm. */
  sizeMm: [number, number, number]
  /** Placed by a client (slicerx_project_move) rather than in the rows. */
  manual: boolean
  /** Degrees the last arrange turned this copy about Z, after its object's rotation; 0 when it is not turned. */
  turnDeg: number
  /** Set when the copy reaches past the rim of a round bed; the slice refuses it until it is moved. */
  offBed?: true
  /** Set when its object is left out of the print: it keeps its place, and the slice leaves it out. */
  printable?: false
}

export interface ProjectSettings {
  name: string
  /** Profile ids from slicerx_list_profiles, applied in order. */
  profiles: string[]
  printer?: string
  filament?: string
  nozzle?: number
}

function num(v: SettingValue | undefined): number | undefined {
  const x = Array.isArray(v) ? v[0] : v
  return typeof x === 'number' ? x : undefined
}

export class McpProject implements PilotProject {
  name: string
  readonly settings: ProjectSettings
  private readonly entries = new Map<string, Entry>()
  private layout: ProjectPlate[] = []
  private projectOverrides: Record<string, SettingValue> = {}
  /** Filaments a client set, by number; the rest follow the filament profile. */
  private filamentSetup: Record<number, FilamentSetup> = {}
  /** The tool of each filament (from 1, index slot - 1) set by hand on a printer whose hotends are its tools; unset is the slicer's pick. */
  private toolMap: number[] | undefined
  /** The project's mixed filaments, shared by every plate. */
  private mixList: MixedFilament[] = []
  private ranges: ProjectHeightRange[] = []
  private nextId = 1
  private nextVolume = 1
  /** Where the last arrange put each plate's copies, while the plate holds the same copies as then. */
  private readonly nested = new Map<number, { key: string; at: Map<string, Spot> }>()
  private readonly feet: FootprintCache = new Map()

  /** `geom` is the geometry engine (sx-geom) arrange nests true outlines with; without it arrange packs boxes (boxPlate). */
  constructor(
    settings: ProjectSettings,
    private readonly store: DataStore,
    private readonly profiles: ProfileCatalog,
    private readonly host: NodeSlicerHost,
    private readonly geom?: EngineCall | undefined,
  ) {
    this.name = settings.name
    this.settings = settings
  }

  machine(): PilotMachine | undefined {
    const printer = this.settings.printer ? this.store.findKnowledge(['printer'], this.settings.printer) : undefined
    const material = this.settings.filament ? this.store.findKnowledge(['filament'], this.settings.filament) : undefined
    if (!printer && !material) return undefined
    return { printer: printer?.name ?? '', material: material?.id ?? '', nozzle: this.settings.nozzle ?? num(this.baseConfig()['nozzle_diameter']) ?? 0.4 }
  }

  /** Adds a loaded mesh as an object. New objects go on plate 1. */
  addMesh(meshId: string, name: string, bboxMm: [number, number, number], triangles: number, copies: number, parts = 1): ProjectObject {
    const id = `obj-${this.nextId++}`
    const obj: ProjectObject = { id, name, bboxMm, triangles, mesh: async () => this.host.parts(meshId) }
    this.entries.set(id, { obj, meshId, parts })
    let first = this.layout.find((p) => p.index === 1)
    if (!first) {
      first = { index: 1, items: [] }
      this.layout.push(first)
    }
    first.items.push({ objectId: id, copies })
    return obj
  }

  /** A generated or found object with its geometry, on a new plate of its own. */
  async addObject(obj: ProjectObject, parts: MeshPart[]): Promise<void> {
    const handle = await this.host.loadParts(obj.name, parts)
    const added: ProjectObject = { ...obj, bboxMm: handle.bboxMm, triangles: handle.triangles, mesh: async () => this.host.parts(handle.id) }
    this.entries.set(obj.id, { obj: added, meshId: handle.id })
    const index = Math.max(0, ...this.layout.map((p) => p.index)) + 1
    this.layout.push({ index, items: [{ objectId: obj.id, copies: 1 }] })
  }

  /** Rotates an object wherever it is placed; its footprint on the plate follows. */
  setRotation(objectId: string, rotate: [number, number, number]): void {
    const e = this.entries.get(objectId)
    if (!e) throw new Error(`No object ${objectId}`)
    unlocked(e)
    e.rotate = rotate
    if (e.meshId) e.obj = { ...e.obj, bboxMm: this.placedBounds(e as Entry & { meshId: string }).size }
  }

  objects(): ProjectObject[] {
    return [...this.entries.values()].map((e) => e.obj)
  }

  plates(): ProjectPlate[] {
    return this.layout.map((p) => ({ ...p, items: p.items.map((i) => ({ ...i })) }))
  }

  /**
   * A new layout (arrange). A locked object stays on the plates it was on, with its copies: a layout that leaves it out
   * keeps it where it was, and one that moves it or changes its copies is refused.
   */
  setPlates(plates: ProjectPlate[]): void {
    const locked = [...this.entries.values()].filter((e) => e.locked)
    const where = (layout: readonly ProjectPlate[], id: string): string =>
      JSON.stringify(layout.flatMap((p) => p.items.filter((i) => i.objectId === id).map((i) => [p.index, i.copies])))
    for (const e of locked) {
      const asked = where(plates, e.obj.id)
      if (asked !== '[]' && asked !== where(this.layout, e.obj.id)) unlocked(e)
    }
    // One the layout names is where it was, so it keeps its turn in the rows; only one left out is put back.
    const out = new Set(locked.map((e) => e.obj.id).filter((id) => where(plates, id) === '[]'))
    const kept = this.layout.flatMap((p) => p.items.filter((i) => out.has(i.objectId)).map((i) => ({ index: p.index, item: { ...i } })))
    this.layout = plates.map((p) => ({ ...p, items: p.items.map((i) => ({ ...i })) }))
    for (const k of kept) {
      let plate = this.layout.find((p) => p.index === k.index)
      if (!plate) {
        plate = { index: k.index, items: [] }
        this.layout.push(plate)
        this.layout.sort((a, b) => a.index - b.index)
      }
      plate.items.push(k.item)
    }
  }

  overrides(): Record<string, SettingValue> {
    return { ...this.projectOverrides }
  }

  setOverrides(changes: Record<string, SettingValue>, clear: readonly string[] = []): void {
    for (const key of clear) delete this.projectOverrides[key]
    for (const [k, v] of Object.entries(changes)) this.projectOverrides[k] = toSchemaValue(this.store.setting(k), v)
  }

  /** The filament type the project's filament profile sets, for filaments no client set (and one added with no type). */
  profileType(): string {
    const t = this.baseConfig()['filament_type']
    const first = Array.isArray(t) ? t[0] : t
    return typeof first === 'string' && first ? first : 'PLA'
  }

  /** Every filament of the project, numbered as the plate uses them. */
  filaments(): ProjectFilament[] {
    return listFilaments(this.filamentSetup, this.profileType())
  }

  /** The project's mixed filaments: a number means the same mix on every plate, as a loaded filament does. */
  mixes(): MixedFilament[] {
    return this.mixList.map((m) => ({ ...m }))
  }

  /** A mix as a client reads it back: with its predicted color (approximate) and its two filaments' colors. */
  describeMix(m: MixedFilament): MixedFilament & { color: string; colors: [string, string] } {
    const color = (n: number) => this.filaments().find((f) => f.slot === n)?.color ?? '#808080'
    const colors: [string, string] = [color(m.components[0]), color(m.components[1])]
    return { ...m, color: mixColor(colors, m.ratio), colors }
  }

  /** Adds a mix to the project, numbered from the top past the loaded filaments. */
  addMix(patch: { name?: string | undefined; components: [number, number]; ratio: [number, number] }): MixedFilament {
    const loaded = this.filaments().length
    const id = nextMixId(this.mixList, loaded)
    if (id === null) throw new Error(`The project has no free number for another mix: it holds ${this.mixList.length}.`)
    const m: MixedFilament = { id, name: (patch.name ?? `Mix of ${patch.components[0]} and ${patch.components[1]}`).trim(), components: patch.components, ratio: patch.ratio }
    const bad = mixProblem(m, [...this.mixList, m], loaded)
    if (bad) throw new Error(bad)
    this.mixList = [...this.mixList, m]
    return m
  }

  /** Changes mix `id`; what is not given stays. */
  updateMix(id: number, patch: { name?: string | undefined; components?: [number, number] | undefined; ratio?: [number, number] | undefined }): MixedFilament {
    const cur = this.mixList.find((m) => m.id === id)
    if (!cur) throw new Error(`The project has no mix ${id}; slicerx_project_mixed_filaments lists them.`)
    const m: MixedFilament = { ...cur, ...(patch.name !== undefined ? { name: patch.name.trim() } : {}), ...(patch.components ? { components: patch.components } : {}), ...(patch.ratio ? { ratio: patch.ratio } : {}) }
    const next = this.mixList.map((o) => (o.id === id ? m : o))
    const bad = mixProblem(m, next, this.filaments().length)
    if (bad) throw new Error(bad)
    this.mixList = next
    return m
  }

  /** Removes mix `id`. Objects on it, on every plate, go back to its first filament. */
  removeMix(id: number): { removed: MixedFilament; moved: number } {
    const cur = this.mixList.find((m) => m.id === id)
    if (!cur) throw new Error(`The project has no mix ${id}; slicerx_project_mixed_filaments lists them.`)
    this.mixList = this.mixList.filter((m) => m.id !== id)
    let moved = 0
    for (const e of this.entries.values()) {
      if (e.filament !== id) continue
      e.filament = cur.components[0]
      moved++
    }
    return { removed: cur, moved }
  }

  /** The mixes plate `index`'s objects print with: the ones its slice sends. */
  private usedMixes(index: number): MixedFilament[] {
    const used = new Set<number>()
    for (const item of this.layout.find((p) => p.index === index)?.items ?? []) for (const f of this.objectFilaments(item.objectId)) used.add(f)
    // Something left on a deleted mix's number: every mix goes, so the engine prints it with the filament it falls back to.
    if ([...used].some((f) => leftOnMix(this.mixList, f))) return this.mixes()
    return this.mixList.filter((m) => used.has(m.id))
  }


  /** Adds a filament after the last one, with the profile's type and the default color unless given. */
  addFilament(patch: { type?: string | undefined; color?: string | undefined }): ProjectFilament {
    const slot = this.filaments().length + 1
    if (slot > MAX_FILAMENTS) throw new Error(`The project already has ${MAX_FILAMENTS} filaments, the most it holds.`)
    // A filament never takes a mix's number: mixes count down from 32, filaments up to the lowest of them.
    const mix = this.mixList.find((m) => m.id === slot)
    if (mix) throw new Error(`Filament ${slot} is the number of mixed filament "${mix.name}". Remove that mix with slicerx_project_remove_mixed_filament to add more filaments.`)
    return this.setFilament(slot, patch, defaultFilament(slot, this.profileType()))
  }

  /** Changes filament `slot`'s type or color; what is not given stays. */
  setFilament(slot: number, patch: { type?: string | undefined; color?: string | undefined }, from?: FilamentSetup): ProjectFilament {
    const cur = from ?? this.filaments().find((f) => f.slot === slot)
    if (!cur) throw new Error(`No filament ${slot}: the project has ${this.filaments().length}. Add one with slicerx_project_add_filament.`)
    const next = { type: patch.type !== undefined ? filamentType(patch.type) : cur.type, color: patch.color !== undefined ? filamentColor(patch.color) : cur.color }
    this.filamentSetup = { ...this.filamentSetup, [slot]: next }
    return { slot, ...next, source: 'set' }
  }

  /** filament_type and filament_colour for the slice, once a client set a filament; until then the profile's alone. */
  private filamentConfig(): Record<string, SettingValue> {
    if (Object.keys(this.filamentSetup).length === 0) return {}
    const list = this.filaments()
    return { filament_type: list.map((f) => f.type), filament_colour: list.map((f) => f.color) }
  }

  /**
   * Puts filament `slot` (1-based) on `tool` (from 1) on a printer whose hotends are its tools (the H3C), as the person
   * picks it in the Filament block; the other filaments keep the tools they print on now. 'auto' gives every filament
   * back to the slicer's pick. Throws with the reason when the map does not fit the printer.
   */
  setTool(slot: number, tool: number | 'auto'): void {
    if (tool === 'auto') {
      this.toolMap = undefined
      return
    }
    const n = this.filaments().length
    if (slot < 1 || slot > n) throw new Error(`No filament ${slot}: the project has ${n}. Add one with slicerx_project_add_filament.`)
    const now = this.hotends()
    const map = Array.from({ length: n }, (_, i) => now?.filaments.find((r) => r.slot === i + 1)?.tool ?? 1)
    map[slot - 1] = tool
    const problem = hotendMapProblem(this.config(this.layout[0]?.index ?? 1) as Record<string, unknown>, map)
    if (problem) throw new Error(problem.charAt(0).toUpperCase() + problem.slice(1))
    this.toolMap = map
  }

  /** The printer's limits a slice of this project is held to, from the printer catalog (the H3C's 65 C chamber). */
  machineLimits(): { chamberMaxC?: number } {
    const ids = [...this.settings.profiles]
    if (this.settings.printer) ids.unshift(`printer:${this.settings.printer}`)
    const printer = slicePrinter(this.profiles, ids, [])
    const chamber = printer ? printerProfile(printer.printerId)?.limits.chamberMaxTemp : undefined
    return chamber ? { chamberMaxC: chamber } : {}
  }

  /**
   * On a printer whose hotends are its tools (the H3C): each project filament on its tool before a slice, by the rule
   * the engine uses with every filament counted as printed, or as the project's overrides set them by hand
   * (`filament_map_mode` Manual with `filament_nozzle_map`). Undefined on any other printer.
   */
  hotends(plateIndex = this.layout[0]?.index ?? 1): ReturnType<typeof hotendReadback> | undefined {
    const cfg = this.config(plateIndex) as Record<string, unknown>
    if (!hotendCount(cfg)) return undefined
    const n = this.filaments().length
    const used = Array.from({ length: n }, (_, i) => i + 1)
    const own = Array.isArray(cfg['filament_nozzle_map']) ? (cfg['filament_nozzle_map'] as unknown[]).map(Number) : []
    const manual = String(cfg['filament_map_mode'] ?? '') === 'Manual' && own.length > 0
    const map = manual ? used.map((s) => own[s - 1] ?? 0) : autoHotends(cfg, n, used)
    return hotendReadback(cfg, map, used, !manual)
  }

  /** The project's profiles in the order they apply, each read on its printer and nozzle, as slicerx_slice_file reads them. */
  private layers(): ProfileDetail[] {
    const ids = [...this.settings.profiles]
    if (this.settings.printer) ids.unshift(`printer:${this.settings.printer}`)
    if (this.settings.filament) ids.push(`filament:${this.settings.filament}`)
    const printer = slicePrinter(this.profiles, ids, [])
    if (printer && this.settings.nozzle !== undefined) printer.nozzle = this.settings.nozzle
    return ids.flatMap((id) => this.profiles.get(id, printer) ?? [])
  }

  private baseConfig(): Record<string, SettingValue> {
    const cfg: Record<string, SettingValue> = { ...defaultConfig(this.store) }
    for (const p of this.layers()) Object.assign(cfg, p.config)
    if (this.settings.nozzle !== undefined) cfg['nozzle_diameter'] = toSchemaValue(this.store.setting('nozzle_diameter'), this.settings.nozzle)
    return cfg
  }

  /** The settings the project's profiles and overrides set, the ones they set to the schema's default too. */
  chosenKeys(): Set<string> {
    return new Set([...this.layers().flatMap((p) => Object.keys(p.config)), ...Object.keys(this.projectOverrides)])
  }

  /**
   * Whether every G-code setting of a slice config is the text SlicerX ships for this project's profiles: the
   * defaults and the SlicerX and maker profiles, with no override, plate setting or other profile changing one.
   */
  gcodeIsShipped(config: Record<string, SettingValue>): boolean {
    const shipped: Record<string, SettingValue> = { ...defaultConfig(this.store) }
    for (const p of this.layers()) {
      for (const [k, v] of Object.entries(p.config)) {
        if (!isGcodeKey(k)) continue
        // A profile SlicerX does not ship sets G-code it cannot vouch for, unless that G-code is the printer's own as
        // SlicerX ships it (a knowledge printer's, shippedPrinterGcode).
        if (!SHIPPED_GCODE_SOURCES.has(p.source) && !p.shippedGcode) return false
        shipped[k] = v
      }
    }
    return Object.entries(config).every(([k, v]) => !isGcodeKey(k) || sameValue(v, shipped[k]))
  }

  config(plateIndex: number): PrintConfig {
    const plate = this.layout.find((p) => p.index === plateIndex)
    const tools = this.toolMap ? { filament_map_mode: 'Manual', filament_nozzle_map: this.toolMap.map((t) => t - 1) } : {}
    // Only the mixes the plate's objects use go to its slice; a plate without one sends none and slices as before.
    const mixes = this.usedMixes(plateIndex)
    const cfg = { ...this.baseConfig(), ...this.filamentConfig(), ...tools, ...this.projectOverrides, ...(plate?.overrides ?? {}), ...(mixes.length ? { [MIX_KEY]: encodeMixes(mixes) } : {}) }
    // Nozzles of different sizes on a two-extruder printer: the map goes by hand, so each object's nozzle is known.
    return { ...cfg, ...seededMapConfig(cfg, this.filaments().length) } as PrintConfig
  }

  /** The filaments an object prints with: the one a client picked, else its parts' own. */
  objectFilaments(objectId: string): number[] {
    const e = this.entries.get(objectId)
    if (!e) throw new Error(`No object ${objectId}`)
    if (!e.meshId) return [e.filament ?? 1]
    const parts = this.host.parts(e.meshId)
    const own = e.filament !== undefined ? [e.filament] : parts.map((p) => p.slot || 1)
    return [...new Set([...own, ...parts.flatMap((p) => paintedFilaments(p.paint?.color))])].sort((a, b) => a - b)
  }

  /**
   * The loaded filaments an object prints with, as the engine prints them: a mix as its two, and a number left on a
   * deleted mix past the loaded filaments as filament 1 (a part) or the part's own filaments (its paint).
   */
  printedFilaments(objectId: string): number[] {
    const e = this.entries.get(objectId)
    if (!e) throw new Error(`No object ${objectId}`)
    const loaded = this.filaments().length
    const as = (f: number, own: readonly number[]): number[] => {
      const mix = this.mixList.find((m) => m.id === f)
      if (mix) return [...mix.components]
      return leftOnMix(this.mixList, f) && f > loaded ? [...own] : [f]
    }
    const parts = e.meshId ? this.host.parts(e.meshId) : []
    if (!parts.length) return as(e.filament ?? 1, [1])
    const out = parts.flatMap((p) => {
      const own = as(e.filament ?? (p.slot || 1), [1])
      return [...own, ...paintedFilaments(p.paint?.color).flatMap((f) => as(f, own))]
    })
    return [...new Set(out)].sort((a, b) => a - b)
  }

  /** Whether the object has color paint on any part. */
  isPainted(objectId: string): boolean {
    const e = this.entries.get(objectId)
    return Boolean(e?.meshId && this.host.parts(e.meshId).some((p) => Object.keys(p.paint?.color ?? {}).length > 0))
  }

  /** Prints every part of an object with filament `slot` (1-based): a loaded filament, or one of the project's mixes. */
  setObjectFilament(objectId: string, slot: number): void {
    const e = this.entries.get(objectId)
    if (!e) throw new Error(`No object ${objectId}`)
    const loaded = this.filaments().length
    const mix = this.mixList.some((m) => m.id === slot)
    if (!Number.isInteger(slot) || slot < 1 || (slot > loaded && !mix)) throw new Error(`No filament ${slot}: the project has ${loaded}${this.mixList.length ? ` and mixes ${this.mixList.map((m) => m.id).join(', ')}` : ''}. Add one with slicerx_project_add_filament.`)
    e.filament = slot
  }

  /** The object's nozzle on a printer whose nozzles differ in size, or a refusal for one on two sizes; null on one size. */
  objectNozzle(objectId: string, cfg: Record<string, unknown> = this.config(this.layout[0]?.index ?? 1)): { nozzle: number; nozzleMm: number } | { conflict: string } | null {
    if (!nozzleKind(cfg)) return null
    const sizes = nozzleSizes(cfg)
    const { map } = filamentMap(cfg, this.filaments().length)
    const used = this.printedFilaments(objectId).map((f) => extruderOf(cfg, map, f))
    const first = used[0] ?? 1
    const other = used.find((x) => Math.abs((sizes[x - 1] ?? 0) - (sizes[first - 1] ?? 0)) >= 1e-3)
    const name = this.entries.get(objectId)?.obj.name ?? objectId
    if (other !== undefined) return { conflict: `${name} prints on nozzles of two sizes (${sizes[first - 1]} mm and ${sizes[other - 1]} mm); an object prints with one nozzle size, so give its parts filaments on nozzles of one size` }
    return { nozzle: first, nozzleMm: sizes[first - 1] ?? 0 }
  }

  /** The printer's nozzles and filament map as a client reads them back, when the nozzles differ in size. */
  private nozzleReadback(): Record<string, unknown> {
    const cfg = this.config(this.layout[0]?.index ?? 1)
    const kind = nozzleKind(cfg)
    if (!kind) return {}
    const sizes = nozzleSizes(cfg)
    const own = filamentMap({ ...this.baseConfig(), ...this.projectOverrides }, this.filaments().length)
    return { nozzles: sizes.map((mm, i) => ({ nozzle: i + 1, name: nozzleName(cfg, i + 1), mm })), ...(kind === 'map' ? { filament_map: { mode: own.mode, map: own.map } } : {}) }
  }

  /**
   * Printing by object, the clearance plan of these placed objects as the app reads it (@slicerx/settings/by-object):
   * the pairs closer than the clearance, the tall ones the gantry or lid would hit, and each one's zone. Null by layer.
   */
  clearanceOf(objects: readonly PlateObject[], cfg: Record<string, SettingValue>): ByObjectReadback | null {
    if (marginText(cfg['print_sequence']) !== 'by object' || objects.length < 2) return null
    const shapes = objects.map((o) => {
      const parts = this.host.parts(o.mesh)
      const m = o.transform ?? [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]
      // Its support's pad counts only when it gets support, as the app counts it (painted blockers count as enforcers).
      const own = o.settings ? { ...cfg, ...o.settings } : cfg
      const enforcers = (o.volumes ?? []).some((v) => v.role === 'support_enforcer') || parts.some((p) => Object.keys(p.paint?.support ?? {}).length > 0)
      return { ...placedShape(o.id, o.name ?? o.id, parts.map((p) => p.positions), m), supported: objectGetsSupport(own, enforcers, parts, m), ...(o.settings ? { settings: o.settings } : {}) }
    })
    return byObjectReadback(byObjectPlan(shapes, cfg))
  }

  /** A plate's by-object clearance plan, its printed copies where they sit; null by layer. */
  byObject(plateIndex: number): ByObjectReadback | null {
    const { objects, placements } = this.layoutPlate(plateIndex)
    const cfg = this.config(plateIndex) as Record<string, SettingValue>
    return this.clearanceOf(objects.filter((_o, k) => placements[k]?.printable !== false), cfg)
  }

  /**
   * heimdall's plate check of a by-object plate as it sits (`sx check`, before a slice): what a slice would be refused
   * for, how sure each finding is, the fixes and what only the slice checks (plateCheckOutput). Null by layer, with
   * fewer than two printed objects, or without the sx engine.
   */
  async plateCheck(plateIndex: number): Promise<PlateCheckOutput | null> {
    if (!this.host.checkPlate) return null
    const cfg = this.config(plateIndex)
    if (marginText((cfg as Record<string, SettingValue>)['print_sequence']) !== 'by object') return null
    const plate = await this.plate(plateIndex)
    if (plate.objects.length < 2) return null
    const ranges = this.heightRangesFor(plate)
    let check
    try {
      check = await this.host.checkPlate({ plate, config: cfg, options: { emitGcode: false, emitPreview: false, ...(ranges.length ? { heightRanges: ranges } : {}) } })
    } catch (e) {
      // The stub engine has no check: the footprint rule's plan is all there is.
      if (e instanceof ToolInputError && e.code === 'engine_unavailable' && /needs the sx engine/.test(e.message)) return null
      throw e
    }
    return plateCheckOutput(check, plate.objects.map((o) => ({ id: o.id, name: o.name ?? o.id })), areaOrigin((cfg as Record<string, SettingValue>)['printable_area']))
  }

  /** The plate's bed: the box of its printable area and, for a delta, the circle. */
  private bed(plateIndex: number): BedArea {
    return bedArea(this.config(plateIndex))
  }

  private rowMargins(plateIndex: number, entries: readonly Entry[]): { edge: number; gap: number } {
    let edge = EDGE_MM
    let gap = GAP_MM
    for (const e of entries) {
      if (!e.meshId) continue
      const [w, h, height] = this.placedBounds(e as Entry & { meshId: string }).size
      const margins = objectPrintMargins({ ...this.config(plateIndex), ...e.settings })
      edge = Math.max(edge, margins.reach({ w, h, height }) + 1)
      gap = Math.max(gap, 2 * margins.grow({ w, h, height }) + 1)
    }
    return { edge, gap }
  }

  /**
   * How many copies of an object fit on a plate: as many as arrange places (arrangePlates), on the object's true outline
   * with the geometry engine, else on its box, clear of the excluded areas and the prime tower's room and, printing by
   * object, the clearance radius apart. Without a mesh, as many as fit in the rows.
   */
  async arrangeCapacity(objectId: string, bed: { x: number; y: number; round?: boolean }, spacing: number, plateIndex: number): Promise<number> {
    const e = this.entries.get(objectId)
    if (!e?.meshId) return this.rowCapacity(objectId, bed, spacing, plateIndex)
    const cfg = this.config(plateIndex)
    const plate = { bed: this.bed(plateIndex), config: cfg, tools: this.toolsOf(cfg, [e]), gapMm: spacing, fixed: [], turn: true }
    const o = this.nestObject(e as Entry & { meshId: string }, cfg, 1)
    if (this.geom) {
      try {
        return await fillCount(this.geom, plate, o, 500, this.feet)
      } catch {
        // The engine failed: count on the boxes, as arrange then places them.
      }
    }
    return boxFillCount(plate, o, 500)
  }

  /**
   * Lays the plates out on true outlines with the geometry engine, as the app's arrange does: each object's outline
   * grown by its brim (sized from its first layer), raft and skirt, clear of the printer's excluded areas, the prime
   * tower's room and the copies a client placed. The layout holds until the plate's copies, rotation, scale or bed
   * change; then the plate goes back to the rows. Without the engine, or when it fails, the same layout runs on the
   * objects' boxes (boxPlate), as the app's arrange does then; the rows never stand in for an arranged plate.
   */
  async arrangePlates(plateIndexes: readonly number[], spacing: number): Promise<PlatesLeftOff | undefined> {
    let leftOff = 0
    for (const index of plateIndexes) {
      this.nested.delete(index)
      const r = await this.nestPlan(index, spacing, new Map(), true)
      for (const n of r?.left.values() ?? []) leftOff += n
    }
    return leftOff > 0 ? { leftOff } : undefined
  }

  /**
   * Arranges one object's copies around the other objects (slicerx_arrange): `copies` on each plate of the plan, the
   * other objects there staying where they are, as fixed obstacles. An object of theirs that hangs past the bed's edge
   * is placed too, unless it is locked or no empty bed holds it. Copies with no room go to new plates after the last,
   * with the plate's printer and settings, as the app's Arrange moves them. The object leaves the plates the plan does
   * not name, and a plate that leaves empty goes; every other object keeps its plate and its place.
   */
  async arrangeObject(objectId: string, plan: readonly ObjectPlan[], spacing: number): Promise<ArrangedObject> {
    const e = unlocked(this.entry(objectId))
    const id = e.obj.id
    const before = new Map(this.layout.map((p) => [p.index, this.sitting(p.index)]))
    const held = new Set(this.layout.filter((p) => p.items.some((i) => i.objectId === id)).map((p) => p.index))
    for (const p of this.layout) p.items = p.items.filter((i) => i.objectId !== id)
    const targets = new Set(plan.map((t) => t.index))
    // The other objects on a plate the object left keep their places, and a plate it leaves empty goes. The plan's
    // plates are the first ones, so their numbers stay.
    for (const index of held) if (!targets.has(index)) this.keepPlaces(index, before.get(index))
    for (const index of [...held].sort((a, b) => b - a)) {
      const plate = this.layout.find((p) => p.index === index)
      if (plate && !targets.has(index) && plate.items.length === 0) this.dropPlate(index)
    }
    for (const t of [...plan].sort((a, b) => a.index - b.index)) {
      let plate = this.layout.find((p) => p.index === t.index)
      if (!plate) {
        plate = { index: t.index, items: [] }
        this.layout.push(plate)
        this.layout.sort((a, b) => a.index - b.index)
      }
      if (t.printerId) plate.printerId = t.printerId
      plate.items.unshift({ objectId: id, copies: t.copies })
    }
    const moved: MovedCopies[] = []
    let leftOff = 0
    for (const t of [...plan].sort((a, b) => a.index - b.index)) {
      const plate = this.layout.find((p) => p.index === t.index)
      if (!plate) continue
      const sits = before.get(t.index) ?? new Map<string, Sitting>()
      const pins = new Map<string, Spot>()
      for (const item of plate.items) {
        if (item.objectId === id) continue
        const other = this.entries.get(item.objectId)
        if (!other?.meshId || other.position) continue
        const copies = Array.from({ length: item.copies }, (_, c) => [`${item.objectId}-${c + 1}`, sits.get(`${item.objectId}-${c + 1}`)] as const)
        // A copy past the edge moves, unless it is locked or too large for any bed: then it stays where it was.
        const stays = other.locked || (copies.some(([, x]) => x && !x.onBed) && !(await this.fitsEmpty(other as Entry & { meshId: string }, t.index, spacing, true)))
        for (const [copyId, x] of copies) if (x && (x.onBed || stays)) pins.set(copyId, x.at)
      }
      const r = await this.nestPlan(t.index, spacing, pins, true)
      if (!r || r.left.size === 0) continue
      this.commitNest(t.index, r.at, r.left)
      const o = await this.toNewPlates(t.index, r.left, spacing)
      moved.push(...o.moved)
      leftOff += o.stuck
    }
    // Each copy of the object where it now is, with its turn.
    const turns = this.layout.flatMap((p) => (p.items.some((i) => i.objectId === id) ? this.safePlacements(p.index).filter((q) => q.objectId === id).map((q) => ({ id: q.id, plate: p.index, turnDeg: q.turnDeg })) : []))
    return { leftOff, moved, turns }
  }

  /**
   * Duplicates an object (slicerx_project_duplicate): each copy a new object, on the plates the object is on, in the
   * rows while they fit the bed, else around what is there. A copy with no room goes to the last plate when it comes
   * after, has the same printer and settings and has room, else to a new plate; it never goes past the bed's edge. An
   * object no empty plate holds is refused before any copy is made. On a plate the last arrange laid out, a copy keeps
   * the turn of the object's first copy there, as Duplicate in the app keeps the copy's turn; on a plate in the rows it
   * is not turned, as nothing in the rows is.
   */
  async duplicate(objectId: string, count: number, spacing = DUPLICATE_GAP_MM): Promise<{ ids: string[]; moved: { objectId: string; from: number; to: number }[] }> {
    const e = this.entry(objectId)
    const homes = this.layout.filter((p) => p.items.some((i) => i.objectId === e.obj.id)).map((p) => p.index)
    for (const h of homes) {
      if (await this.fitsEmpty(e, h, spacing)) continue
      const bed = this.bed(h)
      throw new ToolInputError(`${e.obj.name} has no room even on an empty plate (${round2(e.obj.bboxMm[0])} x ${round2(e.obj.bboxMm[1])} mm with its brim and skirt, on a ${round2(bed.widthMm)} x ${round2(bed.depthMm)} mm bed), so no copy was added. Scale it down or cut it first.`, 'invalid_input', { reason: 'no_room', object: e.obj.id })
    }
    const ids: string[] = []
    const moved: { objectId: string; from: number; to: number }[] = []
    for (let k = 0; k < count; k++) {
      const id = `obj-${this.nextId++}`
      const copy: Entry = { obj: { ...e.obj, id }, meshId: e.meshId }
      if (e.parts !== undefined) copy.parts = e.parts
      if (e.rotate) copy.rotate = [...e.rotate]
      if (e.scale) copy.scale = [...e.scale]
      if (e.settings) copy.settings = { ...e.settings }
      // A copy prints with the filament its original prints with, a mix included (mixes are the project's).
      if (e.filament !== undefined) copy.filament = e.filament
      if (e.volumes) copy.volumes = e.volumes.map((v) => ({ ...v, id: `vol-${this.nextVolume++}`, ...(v.settings ? { settings: { ...v.settings } } : {}) }))
      this.entries.set(id, copy)
      for (const h of homes) {
        const turn = this.sitting(h).get(`${e.obj.id}-1`)?.at[2] ?? 0
        if (await this.placeOn(h, id, spacing, turn)) continue
        moved.push({ objectId: id, from: h, to: await this.overflowOne(h, id, spacing, turn) })
      }
      ids.push(id)
    }
    this.ranges = this.ranges.map((r) => (r.objects?.includes(e.obj.id) ? { ...r, objects: [...r.objects, ...ids] } : r))
    return { ids, moved }
  }

  /**
   * Fills the free room on a plate with copies of an object (slicerx_project_fill_bed), as Fill bed does in the app: as
   * many more copies as fit, up to `max`, nested on their true outlines at any turn about Z (on their boxes without the
   * geometry engine) around every copy already on the plate, which stays where it sits. The new copies are copies of
   * the object, so they print alike and its count on the plate grows. The plate is the first one the object is on
   * unless `plateIndex` names another of its plates. An object no empty plate holds is refused; a bed with no room left
   * adds nothing.
   */
  async fillBed(objectId: string, plateIndex?: number, max = FILL_MAX, spacing = DUPLICATE_GAP_MM): Promise<{ id: string; plate: number; added: number; copies: number }> {
    const e = this.entry(objectId)
    const id = e.obj.id
    const homes = this.layout.filter((p) => p.items.some((i) => i.objectId === id)).map((p) => p.index)
    const index = plateIndex ?? homes[0]
    if (index === undefined) throw new ToolInputError(`${e.obj.name} is on no plate. Put it on one with slicerx_project_move_to_plate first.`)
    if (!homes.includes(index)) throw new ToolInputError(`${e.obj.name} is not on plate ${index}; it is on plate${homes.length > 1 ? 's' : ''} ${homes.join(', ')}.`)
    const plate = this.layout.find((p) => p.index === index)!
    const item = plate.items.find((i) => i.objectId === id)!
    // A placed object's copies stay where they sit too; a locked one keeps its place, so it is refused.
    if (e.position) unlocked(e)
    const room = Math.min(max, FILL_LIMIT - item.copies)
    if (room <= 0) return { id, plate: index, added: 0, copies: item.copies }
    if (!(await this.fitsEmpty(e, index, spacing, true))) {
      const bed = this.bed(index)
      throw new ToolInputError(`${e.obj.name} has no room even on an empty plate (${round2(e.obj.bboxMm[0])} x ${round2(e.obj.bboxMm[1])} mm with its brim and skirt, on a ${round2(bed.widthMm)} x ${round2(bed.depthMm)} mm bed), so no copy was added. Scale it down or cut it first.`, 'invalid_input', { reason: 'no_room', object: id })
    }
    const pins = new Map([...this.sitting(index)].map(([k, x]) => [k, x.at] as [string, Spot]))
    const position = e.position
    const copies = item.copies
    // The copies there now are held where they sit (a placed object's too), and the new ones nest around them.
    delete e.position
    item.copies += room
    const r = await this.nestPlan(index, spacing, pins, true)
    const added = r ? room - (r.left.get(id) ?? 0) : 0
    if (!r || added <= 0) {
      item.copies = copies
      if (position) e.position = position
      return { id, plate: index, added: 0, copies }
    }
    if (r.left.size > 0) this.commitNest(index, r.at, r.left)
    return { id, plate: index, added, copies: copies + added }
  }

  /**
   * Mirrors an object along a bed axis (0 X, 1 Y, 2 Z), as Mirror does in the app: about the middle of its box, so the
   * center of its footprint stays, and it sits on the bed again (see mirroredPose). Every copy follows, wherever it sits.
   */
  mirror(objectId: string, axis: 0 | 1 | 2): string {
    const e = unlocked(this.entry(objectId))
    const pose = mirroredPose(e.rotate ?? [0, 0, 0], e.scale ?? [1, 1, 1], axis)
    if (e.rotate) e.rotate = pose.rotate
    const scale = pose.scale
    if (scale.every((v) => v === 1)) delete e.scale
    else e.scale = scale
    this.refreshBox(e)
    return e.obj.id
  }

  /** Where each copy of a plate sits now, by plate object id: its move in X and Y, and whether its footprint is on the bed. */
  private sitting(plateIndex: number): Map<string, Sitting> {
    const out = new Map<string, Sitting>()
    let laid: { objects: PlateObject[]; placements: Placement[] }
    try {
      laid = this.layoutPlate(plateIndex)
    } catch {
      return out
    }
    const bed = this.bed(plateIndex)
    const tol = 0.02
    laid.objects.forEach((o, k) => {
      const p = laid.placements[k]
      if (!p) return
      const [w, d] = p.sizeMm
      const [cx, cy] = p.centerMm
      const onBed = !p.offBed && cx - w / 2 >= bed.x0 - tol && cy - d / 2 >= bed.y0 - tol && cx + w / 2 <= bed.x0 + bed.widthMm + tol && cy + d / 2 <= bed.y0 + bed.depthMm + tol
      out.set(o.id, { at: [o.transform[12] ?? 0, o.transform[13] ?? 0, p.turnDeg], onBed })
    })
    return out
  }

  /** Keeps the copies in the rows of a plate where they sat (`was`), when every one of them has a place there. */
  private keepPlaces(plateIndex: number, was: ReadonlyMap<string, Sitting> | undefined): void {
    const plate = this.layout.find((p) => p.index === plateIndex)
    if (!plate || !was) return
    const at = new Map<string, Spot>()
    for (const item of plate.items) {
      const e = this.entries.get(item.objectId)
      if (!e?.meshId || e.position) continue
      for (let c = 1; c <= item.copies; c++) {
        const s = was.get(`${item.objectId}-${c}`)
        if (!s) return
        at.set(`${item.objectId}-${c}`, s.at)
      }
    }
    if (at.size > 0) this.nested.set(plateIndex, { key: this.nestKey(plateIndex), at })
  }

  /** Takes a plate out; the plates after it move up one, with their layouts. */
  private dropPlate(index: number): void {
    this.layout = this.layout.filter((p) => p.index !== index).map((p) => (p.index > index ? { ...p, index: p.index - 1 } : p))
    const shifted = [...this.nested].filter(([i]) => i !== index).map(([i, n]) => [i > index ? i - 1 : i, n] as const)
    this.nested.clear()
    for (const [i, n] of shifted) this.nested.set(i, n)
  }

  /**
   * Whether one copy of the object has room on the plate when it is empty: its outline, brim and skirt inside the bed,
   * turned when `turn` is set (arrange turns copies; placing one, as duplicate does, does not).
   */
  private async fitsEmpty(e: Entry & { meshId: string }, plateIndex: number, spacing: number, turn = false): Promise<boolean> {
    const cfg = this.config(plateIndex)
    const plate = { bed: this.bed(plateIndex), config: cfg, tools: this.toolsOf(cfg, [e]), gapMm: spacing, fixed: [], turn }
    const o = this.nestObject(e, cfg, 1)
    if (this.geom) {
      try {
        return (await fillCount(this.geom, plate, o, 1, this.feet)) >= 1
      } catch {
        // The engine failed: the box, as arrange then places it.
      }
    }
    return boxFillCount(plate, o, 1) >= 1
  }

  /** Whether a copy in a plate's rows covers one a client placed; the rows go to the middle of the bed whatever sits there. */
  private rowsMeetPlaced(plateIndex: number): boolean {
    const all = this.safePlacements(plateIndex)
    const meet = (a: Placement, b: Placement): boolean => ([0, 1] as const).every((k) => Math.abs(a.centerMm[k] - b.centerMm[k]) < (a.sizeMm[k] + b.sizeMm[k]) / 2 - 0.02)
    return all.some((a) => a.manual && all.some((b) => !b.manual && meet(a, b)))
  }

  /**
   * Puts one copy of a new object on a plate, clear of the bed's edge: in the rows when the plate is in rows and they
   * still fit the bed clear of the placed copies, else around the copies already there, which stay where they are,
   * turned `turn` degrees about Z after its rotation when the plate keeps an arranged layout (the rows turn nothing).
   * False, with the plate as it was, when there is no room.
   */
  private async placeOn(plateIndex: number, objectId: string, spacing: number, turn = 0): Promise<boolean> {
    const plate = this.layout.find((p) => p.index === plateIndex)
    if (!plate) return false
    const nest = this.nested.get(plateIndex)
    const arranged = nest !== undefined && nest.key === this.nestKey(plateIndex)
    const now = this.sitting(plateIndex)
    plate.items.push({ objectId, copies: 1 })
    if (!arranged && [...this.sitting(plateIndex).values()].every((x) => x.onBed) && !this.rowsMeetPlaced(plateIndex)) return true
    const pins = new Map([...now].map(([id, x]) => [id, x.at] as [string, Spot]))
    const r = await this.nestPlan(plateIndex, spacing, pins, false, arranged && turn ? new Map([[objectId, turn]]) : undefined)
    if (r && r.left.size === 0) return true
    plate.items = plate.items.filter((i) => i.objectId !== objectId)
    return false
  }

  /**
   * Where a copy with no room on plate `from` goes: the last plate when it comes after `from`, has the same printer and
   * settings and has room, else a new plate after the last with `from`'s printer and settings. Returns its number. The
   * copy keeps `turn` on an arranged plate, as placeOn does.
   */
  private async overflowOne(from: number, objectId: string, spacing: number, turn = 0): Promise<number> {
    const src = this.layout.find((p) => p.index === from)
    const last = this.layout[this.layout.length - 1]
    if (last && src && last.index > from && last.printerId === src.printerId && JSON.stringify(last.overrides ?? {}) === JSON.stringify(src.overrides ?? {})) {
      if (await this.placeOn(last.index, objectId, spacing, turn)) return last.index
    }
    const index = this.newPlateLike(from)
    // An empty plate holds it (duplicate checked); the rows set it in the middle.
    if (!(await this.placeOn(index, objectId, spacing))) this.layout.find((p) => p.index === index)?.items.push({ objectId, copies: 1 })
    return index
  }

  /** A new plate after the last, with plate `from`'s printer and settings. Returns its number. */
  private newPlateLike(from: number): number {
    const src = this.layout.find((p) => p.index === from)
    const index = this.addPlate()
    const plate = this.layout.find((p) => p.index === index)
    if (plate && src?.printerId) plate.printerId = src.printerId
    if (plate && src?.overrides) plate.overrides = { ...src.overrides }
    return index
  }

  /**
   * Copies with no room on plate `from` (count by object) go to new plates after the last, as many on each as fit,
   * as the app's Arrange moves them. Copies no empty plate holds stay on the last new plate, and count as stuck.
   */
  private async toNewPlates(from: number, left: ReadonlyMap<string, number>, spacing: number): Promise<{ moved: MovedCopies[]; stuck: number }> {
    const moved: MovedCopies[] = []
    let rest = new Map(left)
    while (rest.size > 0) {
      const index = this.newPlateLike(from)
      const plate = this.layout.find((p) => p.index === index)!
      for (const [objectId, copies] of rest) plate.items.push({ objectId, copies })
      const r = await this.nestPlan(index, spacing, new Map(), true, undefined, true)
      const now = r?.left ?? new Map<string, number>()
      const placed = [...rest].map(([objectId, n]) => [objectId, n - (now.get(objectId) ?? 0)] as const).filter(([, n]) => n > 0)
      if (placed.length === 0) {
        // Nothing fits even an empty bed: they stay here, in the rows, and the result says so.
        for (const [objectId, copies] of rest) moved.push({ objectId, copies, from, to: index })
        return { moved, stuck: [...rest.values()].reduce((a, b) => a + b, 0) }
      }
      if (r && now.size > 0) this.commitNest(index, r.at, now)
      for (const [objectId, copies] of placed) moved.push({ objectId, copies, from, to: index })
      rest = new Map(now)
    }
    return { moved, stuck: 0 }
  }

  /**
   * Keeps a nest that left copies over: they come off the plate (their object keeps the copies placed, renumbered in
   * order), and the plate holds the layout of the rest.
   */
  private commitNest(plateIndex: number, at: ReadonlyMap<string, Spot>, left: ReadonlyMap<string, number>): void {
    const plate = this.layout.find((p) => p.index === plateIndex)
    if (!plate) return
    const kept = new Map<string, Spot>()
    for (const item of plate.items) {
      let n = 0
      for (let c = 1; c <= item.copies; c++) {
        const to = at.get(`${item.objectId}-${c}`)
        if (!to) continue
        n++
        kept.set(`${item.objectId}-${n}`, to)
      }
      item.copies -= left.get(item.objectId) ?? 0
    }
    plate.items = plate.items.filter((i) => i.copies > 0)
    this.nested.set(plateIndex, { key: this.nestKey(plateIndex), at: kept })
  }

  /**
   * Nests one plate: every copy in the rows that `pins` does not hold moves, around the copies a client placed and the
   * ones `pins` holds where they are (their move in X and Y). When every copy finds room the plate keeps the layout
   * (by object, with lanes for copies taller than the gantry rod when that clears more); otherwise the plate is left
   * as it was. With `turn` each moving copy may turn about Z where that packs better, as the app's Arrange turns them;
   * held copies keep the turn they have. `start` gives the moving copies of an object a turn to start from (a duplicate
   * keeps its source copy's turn); a turn the nest adds goes on top of it. On a `fresh` plate (one that arrange's
   * overflow made) the boxes go to the middle of the bed too, as the nest's layout and the app's new plates do. Returns
   * every copy's move and turn by plate object id and how many copies of each moving object found no room; undefined
   * when nothing moves.
   */
  private async nestPlan(index: number, spacing: number, pins: ReadonlyMap<string, Spot>, turn = false, start?: ReadonlyMap<string, number>, fresh = false): Promise<{ at: Map<string, Spot>; left: Map<string, number> } | undefined> {
    const geom = this.geom
    const plate = this.layout.find((p) => p.index === index)
    if (!plate) return undefined
    const cfg = this.config(index)
    const moving: NestObject[] = []
    const fixed: NestObject[] = []
    const entries: Entry[] = []
    // The copy numbers of each moving object, in order, and the copies pins hold.
    const free = new Map<string, number[]>()
    const pinned = new Map<string, Spot>()
    for (const item of plate.items) {
      const e = this.entries.get(item.objectId)
      if (!e?.meshId) continue
      entries.push(e)
      const o = this.nestObject(e as Entry & { meshId: string }, cfg, item.copies)
      if (e.position) {
        const [w, d] = o.size
        for (let c = 0; c < item.copies; c++) fixed.push({ ...o, id: `${item.objectId}-${c + 1}`, copies: 1, at: [e.position[0] - w / 2 + c * (w + GAP_MM) - o.min[0], e.position[1] - d / 2 - o.min[1]] })
        continue
      }
      const mine: number[] = []
      for (let c = 1; c <= item.copies; c++) {
        const id = `${item.objectId}-${c}`
        const at = pins.get(id)
        if (!at) {
          mine.push(c)
          continue
        }
        pinned.set(id, [at[0], at[1], at[2]])
        fixed.push({ ...turnedObject(o, at[2]), id, copies: 1, at: [at[0], at[1]] })
      }
      if (mine.length) {
        moving.push({ ...turnedObject(o, start?.get(item.objectId) ?? 0), copies: mine.length })
        free.set(item.objectId, mine)
      }
    }
    const wanted = moving.reduce((n, o) => n + o.copies, 0)
    if (wanted === 0) return undefined
    const request = { bed: this.bed(index), config: cfg, tools: this.toolsOf(cfg, entries), gapMm: spacing, moving, fixed, center: fixed.length === 0, turn }
    // Copies by number: each object's placements in the order of their copy, on the copy numbers that move.
    const layout = (r: { placements: { id: string; copy: number; angleDeg: number; offset: [number, number] }[] }) => {
      const at = new Map(pinned)
      for (const o of moving) {
        const slots = free.get(o.id) ?? []
        r.placements
          .filter((p) => p.id === o.id)
          .sort((a, b) => a.copy - b.copy)
          .forEach((p, k) => {
            const c = slots[k]
            if (c !== undefined) at.set(`${o.id}-${c}`, [p.offset[0], p.offset[1], turnOf((start?.get(o.id) ?? 0) + p.angleDeg)])
          })
      }
      return at
    }
    // The nest on true outlines, or the boxes when there is no engine or it fails.
    let boxes = !geom
    let at: Map<string, Spot> | undefined
    if (geom) {
      try {
        at = layout(await nestPlate(geom, request, this.feet))
      } catch {
        boxes = true
      }
    }
    at ??= layout(boxPlate(fresh ? request : { ...request, center: false }))
    const left = new Map<string, number>()
    for (const o of moving) {
      const slots = free.get(o.id) ?? []
      const n = slots.filter((c) => !at.has(`${o.id}-${c}`)).length
      if (n > 0) left.set(o.id, n)
    }
    if (left.size > 0) return { at, left }
    this.nested.set(index, { key: this.nestKey(index), at })
    // By object, copies taller than the gantry rod need lanes of their own when the nest left one under the gantry.
    const tall = [...moving, ...fixed].filter((o) => overRod(o.size[2], cfg)).reduce((n, o) => n + o.copies, 0)
    const problems = (b: ByObjectReadback | null) => (b ? b.pairs.length + b.tall.length : 0)
    const before = this.byObject(index)
    if (tall < 2 || !before || before.tall.length === 0) return { at, left }
    try {
      const laned = boxes || !geom ? boxInLanes(request) : await nestInLanes(geom, request, this.feet)
      const lanes = laned ? layout(laned) : undefined
      if (!lanes || lanes.size < at.size) return { at, left }
      this.nested.set(index, { key: this.nestKey(index), at: lanes })
      if (problems(this.byObject(index)) >= problems(before)) this.nested.set(index, { key: this.nestKey(index), at })
      else return { at: lanes, left }
    } catch {
      // The plain layout stays.
    }
    return { at, left }
  }

  /** An object as the nest takes it: its mesh as placed, without the move, and its settings over the plate's. */
  private nestObject(e: Entry & { meshId: string }, cfg: Record<string, SettingValue>, copies: number): NestObject {
    const placed = this.placedBounds(e)
    const meshId = e.meshId
    const enforcers = (e.volumes ?? []).some((v) => v.role === 'support_enforcer') || this.host.parts(meshId).some((p) => Object.keys(p.paint?.support ?? {}).length > 0)
    return { id: e.obj.id, meshId, parts: () => this.host.parts(meshId), linear: this.orientation(e), size: placed.size, min: placed.min, config: { ...cfg, ...e.settings }, enforcers, copies }
  }

  /** How many filaments the printed objects use, a mix as its two, with their modifiers (see plateTools). */
  private toolsOf(cfg: Record<string, SettingValue>, entries: readonly Entry[]): number {
    const printed = entries.filter((e) => e.printable !== false)
    const configs = printed.flatMap((e) => {
      const own = { ...cfg, ...e.settings }
      return [own, ...(e.volumes ?? []).filter((v) => v.role === 'modifier' && v.settings).map((v) => ({ ...own, ...v.settings }))]
    })
    return printed.length ? plateTools(configs, printed.flatMap((e) => this.printedFilaments(e.obj.id))) : plateTools([cfg], [1])
  }

  /** What an arranged layout holds for: the plate's copies, their rotation, scale and place, and the bed. */
  private nestKey(plateIndex: number): string {
    const plate = this.layout.find((p) => p.index === plateIndex)
    const cfg = this.config(plateIndex)
    const items = (plate?.items ?? []).map((i) => {
      const e = this.entries.get(i.objectId)
      return [i.objectId, i.copies, e?.meshId, e?.rotate, e?.scale, e?.position]
    })
    return JSON.stringify([cfg['printable_area'], cfg['bed_exclude_area'], cfg['head_wrap_detect_zone'], items])
  }

  private rowCapacity(objectId: string, bed: { x: number; y: number; round?: boolean }, spacing: number, plateIndex: number): number {
    const e = this.entries.get(objectId)
    if (!e?.meshId) return 0
    const [w, d] = this.placedBounds(e as Entry & { meshId: string }).size
    const actual = this.bed(plateIndex)
    bed = { x: Math.min(bed.x, actual.widthMm), y: Math.min(bed.y, actual.depthMm), round: bed.round || Boolean(actual.circle) }
    const margins = this.rowMargins(plateIndex, [e])
    const gap = Math.max(spacing, margins.gap)
    const { edge } = margins
    let n = Math.min(500, Math.max(0, Math.floor((bed.x - 2 * edge + gap) / (w + gap))) * Math.max(0, Math.floor((bed.y - 2 * edge + gap) / (d + gap))))
    if (bed.round) {
      const c = { cx: bed.x / 2, cy: bed.y / 2, r: Math.min(bed.x, bed.y) / 2 }
      while (n > 0 && roundRows(Array.from({ length: n }, () => ({ w, d })), c, edge, margins.gap).some(([x, y]) => pastRim({ ...c, r: c.r - edge }, { x0: x, y0: y, x1: x + w, y1: y + d }))) n--
    }
    return n
  }

  /** The object's rotation and scale as one 4x4 (column-major, scale first), with no move. */
  private orientation(e: Entry): number[] {
    const m = e.rotate ? [...rotationMatrix(e.rotate)] : [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]
    const s = e.scale ?? [1, 1, 1]
    for (let col = 0; col < 3; col++) for (let row = 0; row < 3; row++) m[col * 4 + row] = (m[col * 4 + row] ?? 0) * (s[col] ?? 1)
    return m
  }

  /** Size and lowest corner of an object as placed: rotation and scale applied. */
  private placedBounds(e: Entry & { meshId: string }): { size: [number, number, number]; min: [number, number, number] } {
    return this.host.boundsAfter(e.meshId, this.orientation(e))
  }

  /**
   * Every copy on a plate with its transform. Copies a client placed (slicerx_project_move) go exactly where it put
   * them; the rest go in rows, and the rows move to the middle of the printable area (from its own corner, so a bed that
   * does not start at 0 works too). On a round bed (a delta) each row is centered and no wider than the circle is at
   * that row, the edge room kept, so no part in the rows reaches past the rim; a placed copy past the rim stays where it
   * is and its placement says offBed. Nothing downstream re-centers the plate: the sx CLI slices it where it is, and a
   * layout left in the front left corner put a skirt or brim off the bed. Every object sits on the bed (its lowest
   * point at Z 0).
   */
  private layoutPlate(plateIndex: number): { objects: PlateObject[]; placements: Placement[] } {
    const bed = this.bed(plateIndex)
    const plate = this.layout.find((p) => p.index === plateIndex)
    if (!plate) throw new Error(`No plate ${plateIndex}`)
    const objects: PlateObject[] = []
    const placements: Placement[] = []
    // Copies in the rows: their index in objects and their footprint. They are set down at 0, 0 and moved once the
    // rows are laid.
    const rowed: number[] = []
    const feet: Foot[] = []
    for (const item of plate.items) {
      const e = this.entries.get(item.objectId)
      if (!e?.meshId) continue
      const placed = this.placedBounds(e as Entry & { meshId: string })
      const [w, d] = placed.size
      const [mx, my, mz] = placed.min
      const m = this.orientation(e)
      for (let c = 0; c < item.copies; c++) {
        // Further copies of a placed object line up to its right.
        const at: [number, number] = e.position ? [e.position[0] - w / 2 + c * (w + GAP_MM), e.position[1] - d / 2] : [0, 0]
        if (!e.position) {
          rowed.push(objects.length)
          feet.push({ w, d })
        }
        const id = `${item.objectId}-${c + 1}`
        // Rotation and scale first (the upper 3x3), then the move that sets the part down at its place.
        const o: PlateObject = { id, name: e.obj.name, mesh: e.meshId, transform: [...m.slice(0, 12), at[0] - mx, at[1] - my, -mz, 1] }
        if (e.settings && Object.keys(e.settings).length) o.settings = { ...e.settings }
        if (e.filament !== undefined) {
          const over = Object.fromEntries(this.host.parts(e.meshId).filter((part) => part.slot !== e.filament).map((part) => [part.name, e.filament!]))
          if (Object.keys(over).length) o.slotOverrides = over
        }
        if (e.volumes?.length) o.volumes = e.volumes.map((v) => ({ name: v.name, role: v.role, mesh: v.meshId, ...(v.settings ? { settings: { ...v.settings } } : {}) }))
        objects.push(o)
        placements.push({ id, objectId: item.objectId, copy: c + 1, centerMm: [at[0] + w / 2, at[1] + d / 2], sizeMm: placed.size, manual: Boolean(e.position), turnDeg: 0, ...(e.printable === false ? { printable: false as const } : {}) })
      }
    }
    const entries = plate.items.flatMap((item) => {
      const entry = this.entries.get(item.objectId)
      return entry ? [entry] : []
    })
    // The last arrange's layout while the plate holds the same copies, else the rows.
    const nest = this.nested.get(plateIndex)
    const nested = nest && nest.key === this.nestKey(plateIndex) && rowed.every((i) => nest.at.has(objects[i]?.id ?? '')) ? nest.at : undefined
    const { edge, gap } = this.rowMargins(plateIndex, entries)
    const spots = nested ? [] : bed.circle ? roundRows(feet, bed.circle, edge, gap) : boxRows(feet, bed, edge, gap)
    rowed.forEach((i, k) => {
      const o = objects[i]
      const p = placements[i]
      if (!o || !p) return
      // The nest gives the whole move in X and Y and the turn; the rows give the front left corner.
      const to = nested?.get(o.id)
      if (to && to[2]) {
        // Turned about Z after the rotation and scale: its box, and so its center and size, follow the turn.
        const linear = turnedLinear(o.transform.slice(0, 12).concat([0, 0, 0, 1]), to[2])
        const turned = this.host.boundsAfter(o.mesh, linear)
        o.transform = [...linear.slice(0, 12), to[0], to[1], o.transform[14] ?? 0, 1]
        p.centerMm = [to[0] + turned.min[0] + turned.size[0] / 2, to[1] + turned.min[1] + turned.size[1] / 2]
        p.sizeMm = turned.size
        p.turnDeg = to[2]
        return
      }
      const at: [number, number] | undefined = to ? [to[0] - (o.transform[12] ?? 0), to[1] - (o.transform[13] ?? 0)] : spots[k]
      if (!at) return
      o.transform[12] = (o.transform[12] ?? 0) + at[0]
      o.transform[13] = (o.transform[13] ?? 0) + at[1]
      p.centerMm = [p.centerMm[0] + at[0], p.centerMm[1] + at[1]]
    })
    for (const p of placements) {
      const [w, d] = p.sizeMm
      if (bed.circle && pastRim(bed.circle, { x0: p.centerMm[0] - w / 2, y0: p.centerMm[1] - d / 2, x1: p.centerMm[0] + w / 2, y1: p.centerMm[1] + d / 2 })) p.offBed = true
      p.centerMm = [round2(p.centerMm[0]), round2(p.centerMm[1])]
    }
    return { objects, placements }
  }

  /** The plate as the slice gets it: every copy where it sits, without the objects left out of the print. */
  async plate(plateIndex: number): Promise<Plate> {
    const bed = this.bed(plateIndex)
    const { objects, placements } = this.layoutPlate(plateIndex)
    const printed = objects.filter((_o, k) => placements[k]?.printable !== false)
    if (printed.length === 0 && objects.length > 0) throw new ToolInputError(`Every object on plate ${plateIndex} is left out of the print. slicerx_project_printable puts one back.`)
    return { bed: { widthMm: bed.widthMm, depthMm: bed.depthMm, heightMm: bed.heightMm, ...(bed.circle ? { round: true } : {}) }, objects: printed }
  }

  /** Where every copy of a plate sits, as the slice will place it. */
  placements(plateIndex: number): Placement[] {
    return this.layoutPlate(plateIndex).placements
  }

  /**
   * Replaces objects with others (cut parts, a repaired or hollowed mesh). Each replacement's geometry is
   * loaded, so it slices. A replacement that keeps an object's id keeps its rotation, scale, place, settings, volumes,
   * filament, lock and print state. The others go on the first object's plate, with its settings, filament and print
   * state, as in the app.
   */
  async replaceObjects(ids: string[], replacements: ProjectObject[]): Promise<void> {
    // A mesh swapped in place (a repair, a hollow) keeps a locked object where it is; a cut into parts does not.
    for (const id of ids) {
      const e = this.entries.get(id)
      const inPlace = replacements.length === 1 && replacements[0]?.id === id
      if (e && !inPlace) unlocked(e)
    }
    const loaded = await Promise.all(
      replacements.map(async (r): Promise<Entry> => {
        const parts = r.mesh ? await r.mesh() : []
        if (parts.length === 0) return { obj: r }
        const handle = await this.host.loadParts(r.name, parts)
        return { obj: { ...r, triangles: handle.triangles, mesh: async () => this.host.parts(handle.id) }, meshId: handle.id }
      }),
    )
    const before = new Map(ids.map((id) => [id, this.entries.get(id)]))
    const first = ids.map((id) => before.get(id)).find(Boolean)
    for (const id of ids) this.entries.delete(id)
    for (const e of loaded) {
      const old = before.get(e.obj.id)
      const kept: Entry = { ...e }
      if (old?.rotate) kept.rotate = old.rotate
      if (old?.scale) kept.scale = old.scale
      if (old?.position) kept.position = old.position
      if (old?.volumes) kept.volumes = old.volumes
      if (old?.locked) kept.locked = true
      const from = old ?? first
      if (from?.settings) kept.settings = { ...from.settings }
      if (from?.filament !== undefined) kept.filament = from.filament
      if (from?.printable === false) kept.printable = false
      this.entries.set(e.obj.id, kept)
    }
    const home = this.layout.find((p) => p.items.some((i) => ids.includes(i.objectId))) ?? this.layout[0]
    for (const p of this.layout) p.items = p.items.filter((i) => !ids.includes(i.objectId) || this.entries.has(i.objectId))
    for (const r of replacements) if (!before.get(r.id)) home?.items.push({ objectId: r.id, copies: 1 })
    this.ranges = this.ranges.map((r) => (r.objects ? { ...r, objects: r.objects.filter((o) => !ids.includes(o) || replacements.some((x) => x.id === o)) } : r))
  }

  private entry(objectId: string): Entry & { meshId: string } {
    const e = this.entries.get(objectId) ?? [...this.entries.values()].find((x) => x.obj.name === objectId)
    if (!e) throw new ToolInputError(`No object ${objectId}. slicerx_project_show lists them.`)
    if (!e.meshId) throw new ToolInputError(`${e.obj.name} has no mesh to place.`)
    return e as Entry & { meshId: string }
  }

  private refreshBox(e: Entry & { meshId: string }): void {
    const s = this.placedBounds(e).size
    e.obj = { ...e.obj, bboxMm: [round2(s[0]), round2(s[1]), round2(s[2])] }
  }

  /** Puts an object's footprint center at (x, y) on the bed, or back in the rows with null. */
  move(objectId: string, position: [number, number] | null): string {
    const e = unlocked(this.entry(objectId))
    if (position) e.position = position
    else delete e.position
    return e.obj.id
  }

  /** Scale per axis, 1 as modeled; [1, 1, 1] clears it. A mirrored axis stays mirrored: its scale keeps its sign. */
  setScale(objectId: string, size: [number, number, number]): string {
    const e = unlocked(this.entry(objectId))
    const was = e.scale ?? [1, 1, 1]
    const scale = size.map((v, k) => ((was[k] ?? 1) < 0 ? -Math.abs(v) : v)) as [number, number, number]
    if (scale.every((v) => v === 1)) delete e.scale
    else e.scale = scale
    this.refreshBox(e)
    return e.obj.id
  }

  /** Sets and clears an object's own settings. */
  setOwnSettings(objectId: string, set: Record<string, SettingValue>, clear: string[]): Record<string, SettingValue> {
    const e = this.entry(objectId)
    const next = { ...(e.settings ?? {}) }
    for (const k of clear) delete next[k]
    for (const [k, v] of Object.entries(set)) next[k] = toSchemaValue(this.store.setting(k), v)
    if (Object.keys(next).length) e.settings = next
    else delete e.settings
    return next
  }

  /** Adds a volume whose mesh the host already holds. */
  addHeldVolume(objectId: string, v: Omit<ProjectVolume, 'id'>): ProjectVolume {
    const e = this.entry(objectId)
    const settings = v.settings ? Object.fromEntries(Object.entries(v.settings).map(([k, x]) => [k, toSchemaValue(this.store.setting(k), x)])) : undefined
    const volume: ProjectVolume = { ...v, id: `vol-${this.nextVolume++}`, ...(settings ? { settings } : {}) }
    e.volumes = [...(e.volumes ?? []), volume]
    return volume
  }

  /**
   * Adds a volume by shape and size, centered in the object's own coordinates: what region_modifiers places with
   * apply (a ring round a hole, a named region), as the app does.
   */
  async addVolume(objectId: string, v: VolumeSpec): Promise<{ id: string }> {
    this.entry(objectId)
    const positions = shapePositions(v.shape, v.centerMm)
    const handle = await this.host.loadParts(v.name, [{ name: v.name, slot: 1, positions, indices: Uint32Array.from({ length: positions.length / 3 }, (_, k) => k) }])
    const shape = `${shapeWords(v.shape)} at [${v.centerMm.map(round2).join(', ')}]`
    return { id: this.addHeldVolume(objectId, { name: v.name, role: v.role, meshId: handle.id, shape, ...(v.settings ? { settings: v.settings } : {}) }).id }
  }

  /** An object's volumes, for a pilot function's read-back. */
  volumes(objectId: string): PilotVolume[] {
    return (this.entry(objectId).volumes ?? []).map((v) => ({ id: v.id, name: v.name, role: v.role, ...(v.settings ? { settings: { ...v.settings } } : {}) }))
  }

  /** Merges settings into an object's own, as slicerx_project_object_settings does without clearing any. */
  setObjectSettings(objectId: string, changes: Record<string, SettingValue>): void {
    this.setOwnSettings(objectId, changes, [])
  }

  objectSettings(objectId: string): Record<string, SettingValue> {
    return { ...(this.entry(objectId).settings ?? {}) }
  }

  removeVolume(objectId: string, volumeId: string): void {
    const e = this.entry(objectId)
    if (!e.volumes?.some((v) => v.id === volumeId)) throw new ToolInputError(`${e.obj.name} has no volume ${volumeId}`)
    e.volumes = e.volumes.filter((v) => v.id !== volumeId)
    if (e.volumes.length === 0) delete e.volumes
  }

  /** The object's own size and lowest corner as modeled, for placing volumes in its coordinates. */
  modelBounds(objectId: string): { min: [number, number, number]; max: [number, number, number] } {
    const e = this.entry(objectId)
    const b = this.host.boundsAfter(e.meshId, [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1])
    return { min: b.min.map(round2) as [number, number, number], max: b.min.map((m, i) => round2(m + (b.size[i] ?? 0))) as [number, number, number] }
  }

  heightRanges(): ProjectHeightRange[] {
    return this.ranges.map((r) => ({ ...r, settings: { ...r.settings }, ...(r.objects ? { objects: [...r.objects] } : {}) }))
  }

  setHeightRanges(ranges: ProjectHeightRange[]): void {
    for (const r of ranges) for (const o of r.objects ?? []) this.entry(o)
    this.ranges = ranges.map((r) => ({
      zFromMm: r.zFromMm,
      zToMm: r.zToMm,
      settings: Object.fromEntries(Object.entries(r.settings).map(([k, v]) => [k, toSchemaValue(this.store.setting(k), v)])),
      ...(r.objects ? { objects: r.objects.map((o) => this.entry(o).obj.id) } : {}),
    }))
  }

  /** The height ranges for a plate the slice was built from, naming its plate objects (every copy). */
  heightRangesFor(plate: Plate): HeightRange[] {
    if (this.ranges.length === 0) return []
    const objectOf = (plateObjectId: string): string => plateObjectId.replace(/-\d+$/, '')
    return this.ranges.flatMap((r) => {
      if (!r.objects) return [{ zFromMm: r.zFromMm, zToMm: r.zToMm, settings: r.settings }]
      const ids = plate.objects.filter((o) => r.objects?.includes(objectOf(o.id))).map((o) => o.id)
      return ids.length ? [{ zFromMm: r.zFromMm, zToMm: r.zToMm, settings: r.settings, objects: ids }] : []
    })
  }

  /** Adds an empty plate and returns its number. */
  addPlate(): number {
    const index = Math.max(0, ...this.layout.map((p) => p.index)) + 1
    this.layout.push({ index, items: [] })
    return index
  }

  /** Removes a plate; its objects go to `moveTo`, or the plate must be empty. Plates after it move up one. */
  removePlate(index: number, moveTo?: number): void {
    const plate = this.layout.find((p) => p.index === index)
    if (!plate) throw new ToolInputError(`No plate ${index}`)
    if (plate.items.length && moveTo === undefined) throw new ToolInputError(`Plate ${index} holds ${plate.items.length} object(s). Name a plate to move them to (move_to), or move them first.`)
    if (moveTo !== undefined) {
      const target = this.layout.find((p) => p.index === moveTo)
      if (!target || moveTo === index) throw new ToolInputError(`No other plate ${moveTo} to move the objects to`)
      for (const item of plate.items) addItem(target, item.objectId, item.copies)
    }
    this.dropPlate(index)
  }

  /** Moves every copy of an object to one plate. */
  moveToPlate(objectId: string, index: number): void {
    const e = unlocked(this.entry(objectId))
    const target = this.layout.find((p) => p.index === index)
    if (!target) throw new ToolInputError(`No plate ${index}. slicerx_project_plate_add makes one.`)
    let copies = 0
    for (const p of this.layout) {
      for (const i of p.items) if (i.objectId === e.obj.id) copies += i.copies
      p.items = p.items.filter((i) => i.objectId !== e.obj.id)
    }
    addItem(target, e.obj.id, Math.max(1, copies))
  }

  /** Gives an object a new name; its id stays. */
  rename(objectId: string, name: string): string {
    const e = this.entries.get(objectId) ?? [...this.entries.values()].find((x) => x.obj.name === objectId)
    if (!e) throw new ToolInputError(`No object ${objectId}. slicerx_project_show lists them.`)
    const clean = name.trim()
    if (!clean) throw new ToolInputError('The new name is empty.')
    if (/^obj-\d+$/.test(clean)) throw new ToolInputError(`${clean} reads as an object id; pick another name.`)
    e.obj = { ...e.obj, name: clean }
    return e.obj.id
  }

  /** Locks or unlocks an object, as Lock on the ring does. */
  setLocked(objectId: string, locked: boolean): string {
    const e = this.entry(objectId)
    if (locked) e.locked = true
    else delete e.locked
    return e.obj.id
  }

  /** Whether an object is locked (slicerx_project_lock). */
  isLocked(objectId: string): boolean {
    return Boolean(this.entry(objectId).locked)
  }

  /** Puts an object in the print or leaves it out, as Leave out of the print does in the app. It keeps its place. */
  setPrintable(objectId: string, printable: boolean): string {
    const e = this.entry(objectId)
    if (printable) delete e.printable
    else e.printable = false
    return e.obj.id
  }

  /** Centers an object's footprint on its plate's bed, as Center on the bed does; it stays there. */
  center(objectId: string): { id: string; position: [number, number] } {
    const e = unlocked(this.entry(objectId))
    const plate = this.layout.find((p) => p.items.some((i) => i.objectId === e.obj.id))?.index ?? 1
    const bed = this.bed(plate)
    const position: [number, number] = bed.circle ? [round2(bed.circle.cx), round2(bed.circle.cy)] : [round2(bed.x0 + bed.widthMm / 2), round2(bed.y0 + bed.depthMm / 2)]
    e.position = position
    return { id: e.obj.id, position }
  }

  /** The separate bodies of an object's mesh, as modeled. */
  private bodies(e: Entry & { meshId: string }): Float32Array[] {
    return splitBodies(positionsFromParts(this.host.parts(e.meshId)))
  }

  /**
   * Split to parts: each separate body becomes a part of the same object, as Split to parts does in the app. The
   * object keeps its id, place, rotation, scale, settings and volumes. Returns the part count.
   */
  async splitParts(objectId: string): Promise<{ id: string; parts: number }> {
    const e = this.entry(objectId)
    const bodies = this.bodies(e)
    if (bodies.length <= (e.parts ?? 1)) throw new ToolInputError(`${e.obj.name} is one piece; there is nothing to split.`)
    const handle = await this.host.loadParts(e.obj.name, bodies.map((positions, k) => ({ name: `${e.obj.name} part ${k + 1}`, slot: 1, positions, indices: Uint32Array.from({ length: positions.length / 3 }, (_, v) => v) })))
    e.meshId = handle.id
    e.parts = bodies.length
    e.obj = { ...e.obj, triangles: handle.triangles, mesh: async () => this.host.parts(handle.id) }
    return { id: e.obj.id, parts: bodies.length }
  }

  /**
   * Split to objects: each separate body becomes an object of its own, named after the source with a number, as Split
   * to objects does in the app. Each keeps the source's rotation, scale, settings, filament, volumes, lock and print
   * state, on the same plates with the same copies; a source a client placed leaves each piece where it was. Height ranges for
   * the source cover the pieces. The source goes. Returns the new ids.
   */
  async splitObjects(objectId: string): Promise<string[]> {
    const e = this.entry(objectId)
    const bodies = this.bodies(e)
    if (bodies.length < 2) throw new ToolInputError(`${e.obj.name} is one piece; there is nothing to split.`)
    const src = this.placedBounds(e)
    const mid = (b: { size: [number, number, number]; min: [number, number, number] }, k: 0 | 1): number => b.min[k] + b.size[k] / 2
    const made: Entry[] = []
    for (const [k, positions] of bodies.entries()) {
      const id = `obj-${this.nextId++}`
      const name = `${e.obj.name} ${k + 1}`
      const handle = await this.host.loadParts(name, [{ name, slot: 1, positions, indices: Uint32Array.from({ length: positions.length / 3 }, (_, v) => v) }])
      const piece: Entry = { obj: { id, name, bboxMm: handle.bboxMm, triangles: handle.triangles, mesh: async () => this.host.parts(handle.id) }, meshId: handle.id }
      if (e.rotate) piece.rotate = [...e.rotate]
      if (e.scale) piece.scale = [...e.scale]
      if (e.settings) piece.settings = { ...e.settings }
      if (e.filament !== undefined) piece.filament = e.filament
      if (e.volumes) piece.volumes = e.volumes.map((v) => ({ ...v, id: `vol-${this.nextVolume++}`, ...(v.settings ? { settings: { ...v.settings } } : {}) }))
      if (e.locked) piece.locked = true
      if (e.printable === false) piece.printable = false
      const at = this.placedBounds(piece as Entry & { meshId: string })
      if (e.position) piece.position = [round2(e.position[0] + mid(at, 0) - mid(src, 0)), round2(e.position[1] + mid(at, 1) - mid(src, 1))]
      piece.obj = { ...piece.obj, bboxMm: at.size.map(round2) as [number, number, number] }
      made.push(piece)
    }
    const ids = made.map((m) => m.obj.id)
    // The pieces take the source's place in the list, so the objects keep their order.
    const order = [...this.entries.entries()]
    this.entries.clear()
    for (const [id, x] of order) {
      if (id !== e.obj.id) this.entries.set(id, x)
      else for (const m of made) this.entries.set(m.obj.id, m)
    }
    for (const p of this.layout) p.items = p.items.flatMap((i) => (i.objectId === e.obj.id ? ids.map((id) => ({ objectId: id, copies: i.copies })) : [i]))
    this.ranges = this.ranges.map((r) => (r.objects?.includes(e.obj.id) ? { ...r, objects: r.objects.flatMap((o) => (o === e.obj.id ? ids : [o])) } : r))
    return ids
  }

  /** An object's id, rotation and scale, for turning a face of its mesh as modeled. */
  pose(objectId: string): { id: string; rotate: [number, number, number]; scale: [number, number, number] } {
    const e = this.entry(objectId)
    return { id: e.obj.id, rotate: e.rotate ?? [0, 0, 0], scale: e.scale ?? [1, 1, 1] }
  }

  /** Takes an object out of the project. */
  removeObject(objectId: string): void {
    const e = this.entry(objectId)
    this.entries.delete(e.obj.id)
    for (const p of this.layout) p.items = p.items.filter((i) => i.objectId !== e.obj.id)
    this.ranges = this.ranges.flatMap((r) => {
      if (!r.objects) return [r]
      const left = r.objects.filter((o) => o !== e.obj.id)
      return left.length ? [{ ...r, objects: left }] : []
    })
  }

  describe(): Record<string, unknown> {
    const plateOf = (id: string): number[] => this.layout.filter((p) => p.items.some((i) => i.objectId === id)).map((p) => p.index)
    return {
      name: this.name,
      settings: this.settings,
      machine: this.machine() ?? null,
      objects: this.objects().map((o) => {
        const e = this.entries.get(o.id)
        return {
          id: o.id,
          name: o.name,
          bbox_mm: o.bboxMm,
          triangles: o.triangles ?? null,
          has_mesh: Boolean(e?.meshId),
          parts: e?.parts ?? 1,
          ...(e?.meshId ? { model_bounds: this.modelBounds(o.id) } : {}),
          plates: plateOf(o.id),
          rotate: e?.rotate ?? [0, 0, 0],
          scale: e?.scale ?? [1, 1, 1],
          position: e?.position ?? null,
          locked: Boolean(e?.locked),
          printable: e?.printable !== false,
          settings: e?.settings ?? {},
          volumes: (e?.volumes ?? []).map((v) => ({ id: v.id, name: v.name, role: v.role, shape: v.shape, ...(v.settings ? { settings: v.settings } : {}) })),
          ...(e?.filament !== undefined ? { filament: e.filament } : {}),
          ...this.nozzleOf(o.id),
        }
      }),
      ...this.nozzleReadback(),
      bed: describeBed(this.bed(this.layout[0]?.index ?? 1)),
      plates: this.plates().map((p) => ({ ...p, placements: this.safePlacements(p.index), ...this.safeByObject(p.index) })),
      ...(this.mixList.length ? { mixed_filaments: this.mixList.map((m) => this.describeMix(m)) } : {}),
      filaments: this.filaments(),
      ...(this.hotends() ? { hotends: this.hotends() } : {}),
      overrides: this.projectOverrides,
      height_ranges: this.heightRanges(),
    }
  }

  private nozzleOf(objectId: string): Record<string, unknown> {
    try {
      const n = this.objectNozzle(objectId)
      if (!n) return {}
      return 'conflict' in n ? { nozzle: null, nozzleConflict: n.conflict } : n
    } catch {
      return {}
    }
  }

  private safeByObject(index: number): { byObject?: ByObjectReadback } {
    try {
      const plan = this.byObject(index)
      return plan ? { byObject: plan } : {}
    } catch {
      return {}
    }
  }

  private safePlacements(index: number): Placement[] {
    try {
      return this.placements(index)
    } catch {
      return []
    }
  }
}

/**
 * The rotation and scale of an object mirrored along a bed axis (0 X, 1 Y, 2 Z). A mirror M along a bed axis of the
 * object as placed, M R S, is M R M applied to the model mirrored along its own same axis, M S. So that axis of the
 * scale turns negative, and the rotation about each of the other two axes turns the other way: M turns a rotation
 * about another axis back and leaves the one about its own axis, whatever order the three come in.
 */
export function mirroredPose(rotate: readonly [number, number, number], scale: readonly [number, number, number], axis: 0 | 1 | 2): { rotate: [number, number, number]; scale: [number, number, number] } {
  return {
    rotate: rotate.map((v, k) => (k === axis || v === 0 ? v : -v)) as [number, number, number],
    scale: scale.map((v, k) => (k === axis ? -v : v)) as [number, number, number],
  }
}

/** The entry, when it is not locked; a locked one is refused with how to unlock it. */
function unlocked<E extends Entry>(e: E): E {
  if (e.locked) throw new ToolInputError(`${e.obj.name} is locked. Unlock it first with slicerx_project_lock (locked: false).`)
  return e
}

function addItem(plate: ProjectPlate, objectId: string, copies: number): void {
  const at = plate.items.find((i) => i.objectId === objectId)
  if (at) at.copies += copies
  else plate.items.push({ objectId, copies })
}

function round2(v: number): number {
  return Math.round(v * 100) / 100
}

/** A turn in degrees as the read-back gives it: from 0 up to 360, to a hundredth. */
function turnOf(deg: number): number {
  const d = round2(((deg % 360) + 360) % 360)
  return d >= 360 ? 0 : d
}

function shapePositions(shape: VolumeShape, center: [number, number, number]): Float32Array {
  if (shape.kind === 'box') return boxPositions(shape.sizeMm, center)
  if (shape.kind === 'cylinder') return cylinderPositions(shape.diameterMm, shape.heightMm, center)
  return spherePositions(shape.diameterMm, center)
}

/** The shape as slicerx_project_add_volume words it in the read-back. */
function shapeWords(shape: VolumeShape): string {
  if (shape.kind === 'box') return `box ${shape.sizeMm.map(round2).join(' x ')} mm`
  if (shape.kind === 'cylinder') return `cylinder ${round2(shape.diameterMm)} mm across, ${round2(shape.heightMm)} mm tall,`
  return `sphere ${round2(shape.diameterMm)} mm across`
}
