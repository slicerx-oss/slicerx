// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// What arrange keeps clear of and the request sx-geom's nest takes, shared by the app and the MCP server so both lay a
// plate out the same way: the printer's excluded areas, the prime tower's room, and each part's outline with how far
// its first layer and its print reach past it (print-margins.ts). Pure, so either host runs it next to its own engine
// call: the app's geometry worker, the server's sx-geom.
import type { SettingValue } from '@slicerx/contracts'
import { MARGIN_SAFETY_MM } from './margin-safety'
import { marginFlag as flag, marginNumber as num, marginText as text, objectPrintMargins, settingNumber, skirtSettings, widthMm, type FirstLayerShape, type PrintSize } from './print-margins'

type Pt = [number, number]

export interface Rect {
  x: number
  y: number
  w: number
  h: number
}

export { MARGIN_SAFETY_MM }

// The printer's `bed_exclude_area` as polygons. Profiles store it as a list of points, either as number pairs
// (resolved profiles) or as "XxY" text (the profile files' own form, and what a person types in printer settings). Up
// to four points are one polygon; a longer list is one per four points, which is how the Qidi X-Plus 4 lists its two
// corner strips. A list or group without area, such as the usual [[0, 0]], means none.

function point(v: unknown): Pt | null {
  if (Array.isArray(v) && v.length === 2 && v.every((n) => typeof n === 'number' && Number.isFinite(n))) return [v[0] as number, v[1] as number]
  if (typeof v === 'string') {
    const m = /^\s*(-?\d+(?:\.\d+)?)\s*x\s*(-?\d+(?:\.\d+)?)\s*$/i.exec(v)
    if (m) return [Number(m[1]), Number(m[2])]
  }
  return null
}

function area(p: readonly Pt[]): number {
  let a = 0
  for (let i = 0; i < p.length; i++) {
    const [x0, y0] = p[i] as Pt
    const [x1, y1] = p[(i + 1) % p.length] as Pt
    a += x0 * y1 - x1 * y0
  }
  return Math.abs(a) / 2
}

/** Polygons to hatch on the bed; empty when the printer has none. */
export function excludedPolygons(value: unknown): Pt[][] {
  const items = typeof value === 'string' ? value.split(',') : Array.isArray(value) ? value : []
  const pts = items.map(point).filter((p): p is Pt => p !== null)
  return groups(pts).filter((g) => g.length >= 3 && area(g) > 0.01)
}

/** One polygon of up to four points, else one per four points with a shorter tail dropped. */
function groups<T>(pts: readonly T[]): T[][] {
  if (pts.length <= 4) return [[...pts]]
  const out: T[][] = []
  for (let i = 0; i + 4 <= pts.length; i += 4) out.push(pts.slice(i, i + 4))
  return out
}

/**
 * The printer profile keys that name areas of the bed nothing may print in, as the slice reads them
 * (packages/core/src/collide/plate.rs `zones`): the excluded areas, and the corner a printer runs its nozzle wrap
 * check in (the Bambu Lab A1 family). Arrange, the plate and the MCP server's arrange keep off all of them.
 */
export const KEEP_OUT_KEYS = ['bed_exclude_area', 'head_wrap_detect_zone'] as const

/** Every keep-out area of `cfg` (KEEP_OUT_KEYS) as polygons, machine coordinates. */
export function keepOutPolygons(cfg: Readonly<Record<string, unknown>>): Pt[][] {
  return KEEP_OUT_KEYS.flatMap((k) => excludedPolygons(cfg[k]))
}

/** The box around each keep-out area of `cfg` (keepOutPolygons), machine coordinates. */
export function keepOutBoxes(cfg: Readonly<Record<string, unknown>>): Rect[] {
  return KEEP_OUT_KEYS.flatMap((k) => excludeBoxes(cfg[k]))
}

/** The box around each polygon of a `bed_exclude_area` value (see `excludedPolygons`), in machine coordinates. */
export function excludeBoxes(points: unknown): Rect[] {
  return excludedPolygons(points).map((pts) => {
    const xs = pts.map((p) => p[0])
    const ys = pts.map((p) => p[1])
    return { x: Math.min(...xs), y: Math.min(...ys), w: Math.max(...xs) - Math.min(...xs), h: Math.max(...ys) - Math.min(...ys) }
  })
}

/** The prime tower as the plate knows it: who picks its spot, where a hand placed one stands, and how big the last slice made it. */
export interface TowerState {
  /** The engine picks the spot (`prime_tower_auto_position`). */
  auto: boolean
  /** The hand placed front left corner on the plate, mm, used while auto is off. */
  x: number
  y: number
  /** The tower the last slice laid down: width and depth, mm, and its turn, degrees. */
  size?: { width: number; depth: number; angle: number }
}

/** The printable area as the plate counts it: where its front left corner sits on the machine, and its size when known. */
export interface PlateArea {
  origin: readonly [number, number]
  size: { widthMm: number; depthMm: number } | null
}

/** The box `[min x, min y, max x, max y]` of a tower `w` by `d` with `margin` round it, from its front left corner, turned about it by `deg`. */
function towerReach(w: number, d: number, deg: number, margin: number): [number, number, number, number] {
  const a = (deg * Math.PI) / 180
  const c = Math.cos(a)
  const s = Math.sin(a)
  const pts = ([[-margin, -margin], [w + margin, -margin], [w + margin, d + margin], [-margin, d + margin]] as const).map(([x, y]) => [x * c - y * s, x * s + y * c] as const)
  return [Math.min(...pts.map((p) => p[0])), Math.min(...pts.map((p) => p[1])), Math.max(...pts.map((p) => p[0])), Math.max(...pts.map((p) => p[1]))]
}

/**
 * A smooth timelapse (`timelapse_type` 1) on a Bambu Lab printer with the prime tower on: the engine prints the tower on
 * every layer then, with one filament too (packages/core/src/timelapse.rs `smooth_tower`). Not in spiral vase or when
 * printing by object, where no smooth shots are taken.
 */
export function smoothTimelapseTower(cfg: Readonly<Record<string, unknown>>): boolean {
  const c = cfg as Record<string, SettingValue>
  const model = text(c['printer_model'])
  const bambu = text(c['gcode_flavor']) === 'bambu' || model.startsWith('Bambu Lab')
  return bambu && num(c['timelapse_type'], 0) === 1 && flag(c['enable_prime_tower']) && !flag(c['spiral_mode']) && text(c['print_sequence']) !== 'by object'
}

/**
 * The room the prime tower takes when the plate prints in two or more filaments, or with a smooth timelapse
 * (smoothTimelapseTower), in plate coordinates: the tower, its
 * brim and 1 mm, the room the engine keeps objects' first layers out of (they keep their own brim and 1 mm more). The
 * size is what the last slice gave the tower, else `prime_tower_width` square. A hand placed tower is a fixed place
 * nothing may print on (`keepOut`). While the engine picks the spot (auto, the default), arrange keeps room for it at
 * the configured spot (`towerRoom`): the engine then finds that spot clear, or a nearer clear one. Either is pulled
 * onto the bed the way the engine pulls a tower there: its brim 1 mm inside the edge, past the loops of a skirt round
 * the plate.
 */
export function towerRoomOf(cfg: Record<string, SettingValue>, tools: number, plate: PlateArea, tower?: TowerState): { keepOut: Rect[]; towerRoom: Rect[] } {
  if ((tools < 2 && !smoothTimelapseTower(cfg)) || !flag(cfg['enable_prime_tower'])) return { keepOut: [], towerRoom: [] }
  const auto = tower ? tower.auto : cfg['prime_tower_auto_position'] === undefined || flag(cfg['prime_tower_auto_position'])
  // The configuration places the tower on the machine; the plate counts from the printable area's corner.
  const [ox, oy] = plate.origin
  let x = tower && !tower.auto ? tower.x : num(cfg['wipe_tower_x'], 15) - ox
  let y = tower && !tower.auto ? tower.y : num(cfg['wipe_tower_y'], 220) - oy
  // Unset, the width sx prints the tower at: the schema default, as for the skirt keys.
  const width = tower?.size?.width ?? Math.max(5, settingNumber(cfg, 'prime_tower_width'))
  const depth = tower?.size?.depth ?? width
  const angle = tower?.size?.angle ?? num(cfg['wipe_tower_rotation_angle'], 0)
  const brim = Math.max(0, num(cfg['prime_tower_brim_width'], 3))
  const bed = plate.size
  if (bed) {
    const skirt = skirtSettings(cfg)
    const skirted = skirt.loops > 0 && (skirt.height > 0 || skirt.shield)
    const nozzle = num(cfg['nozzle_diameter'], 0.4)
    const spacing = Math.max(widthMm(cfg['line_width'], nozzle, 0), nozzle * 1.2)
    const edge = 1 + (skirted ? skirt.distance + skirt.loops * spacing : 0)
    const r = towerReach(width, depth, angle, brim)
    const inside = (v: number, lo: number, hi: number) => (hi < lo ? v : Math.min(hi, Math.max(lo, v)))
    x = inside(x, edge - r[0], bed.widthMm - edge - r[2])
    y = inside(y, edge - r[1], bed.depthMm - edge - r[3])
  }
  const r = towerReach(width, depth, angle, brim + MARGIN_SAFETY_MM)
  const box = [{ x: x + r[0], y: y + r[1], w: r[2] - r[0], h: r[3] - r[1] }]
  return auto ? { keepOut: [], towerRoom: box } : { keepOut: box, towerRoom: [] }
}

/**
 * The clearance radius a plate printed by object is held to, the engine's own choice (collide `clearance_radius`):
 * Bambu Studio's `extruder_clearance_max_radius` on a Bambu Lab printer, `extruder_clearance_radius` on the others.
 * The by-object check and arrange both take it from here, so arrange spaces a plate the way the check reads it.
 */
export function clearanceRadius(cfg: Record<string, SettingValue>): number {
  const model = cfg['printer_model']
  const bambu = cfg['gcode_flavor'] === 'bambu' || (typeof model === 'string' && model.startsWith('Bambu Lab'))
  const radius = num(cfg['extruder_clearance_radius'], 40)
  // Orca's Bambu Lab profiles carry the max radius in extruder_clearance_radius (73 mm for the A1).
  return bambu ? Math.max(num(cfg['extruder_clearance_max_radius'], 68), radius) : radius
}

/**
 * The margins of a plate: what prints round each object (print-margins.ts), the spacing of a plate printed by object,
 * and the prime tower's place or room for a plate printed in `tools` filaments (or with a smooth timelapse).
 */
export function plateMargins(cfg: Record<string, SettingValue>, tools: number, plate: PlateArea, tower?: TowerState) {
  // Printing by object, arrange keeps the clearance the by-object check holds the plate to between objects.
  const byObject = text(cfg['print_sequence']) === 'by object'
  return {
    ...(byObject ? { apart: Math.max(0, clearanceRadius(cfg)) + MARGIN_SAFETY_MM } : {}),
    ...objectPrintMargins(cfg),
    ...towerRoomOf(cfg, tools, plate, tower),
  }
}

/** An outline seen from above, as sx-geom gives and takes it: the outer ring and its holes, mm. */
export interface NestOutline {
  outer: Pt[]
  holes: Pt[][]
}

/** What an object covers seen from above (`nest.footprint`): its outline, its exact hull, and what it stands on when asked. */
export interface NestFootprint {
  polygons: NestOutline[]
  hull: Pt[]
  /** Its first layer: everything up to the cut asked for above its lowest point. */
  base?: NestOutline[]
}

/** How far what prints round an object reaches past it, as print-margins.ts gives it, plus a by-object plate's spacing. */
export interface NestMargins {
  grow(size: PrintSize, base?: readonly FirstLayerShape[]): number
  reach(size: PrintSize, base?: readonly FirstLayerShape[], hull?: readonly Pt[]): number
  skirt: boolean
  /** Printing by object: the extruder clearance between objects, mm. */
  apart?: number
}

export interface NestItem {
  id: string
  polygons: NestOutline[]
  hull: Pt[]
  grow: number
  reach: number
  copies: number
  /**
   * Printing by object: how far the by-object check counts what the object prints round itself (by-object.ts
   * arrangeReach: its own brim, its support pad only when it gets support, a skirt of its own). Unset, `reach`.
   */
  apartReach?: number
}

/** Turn step for arrange and fill the bed, degrees, when turning is allowed. */
export const NEST_STEP_DEFAULT = 10

/**
 * The work each effort may spend after the first layout, in sx-geom's units (vertices through its polygon operations;
 * packages/geom/src/nest/place.rs DEFAULT_BUDGET is normal). Counted work, not time, so the same plate gives the same
 * layout on any machine. Normal is about a second on a typical plate in the browser and a few on a crowded one.
 */
export const NEST_BUDGET = { quick: 1.5e6, normal: 6e6, thorough: 24e6 } as const

export const rectOutline = (r: Rect): NestOutline => ({ outer: [[r.x, r.y], [r.x + r.w, r.y], [r.x + r.w, r.y + r.h], [r.x, r.y + r.h]], holes: [] })

/**
 * One object for the nest: its footprint (the box `bounds` when it has no outline, such as a point cloud or a part
 * still loading) grown by what prints round it. The automatic brim grows from the first layer; without one (nothing
 * touches the bed) the bounds estimate it.
 */
export function nestItem(id: string, foot: NestFootprint, size: PrintSize, bounds: Rect | undefined, margins: NestMargins, copies = 1): NestItem {
  let { polygons, hull } = foot
  if (polygons.length === 0 && bounds) {
    polygons = [rectOutline(bounds)]
    hull = []
  }
  const first = foot.base && foot.base.length > 0 ? foot.base : undefined
  return { id, polygons, hull, grow: margins.grow(size, first), reach: margins.reach(size, first, hull.length >= 3 ? hull : undefined), copies }
}

/**
 * The spacing a plate printed by object keeps between footprints, mm: `apart` (the clearance radius and the safety)
 * and the farthest of the objects' `reaches`, what each prints round itself (brim, raft, support pad, its own skirt).
 * heimdall holds every move of the object printing to the radius from the finished object's footprint
 * (core/src/collide/walk.rs, the close check), its brim and skirt moves too, so the reach comes on top of the radius.
 * Undefined by layer.
 */
export function byObjectApart(apart: number | undefined, reaches: readonly number[]): number | undefined {
  return apart ? apart + Math.max(0, ...reaches) : apart
}

/**
 * How a plate printed by object spaces its pairs: `farthest`, every pair keeps `apart` and the farthest reach on the
 * plate; `own`, each object keeps its own reach on its side, so a pair keeps `apart` and both its reaches.
 */
export type ByObjectSpacingMode = 'farthest' | 'own'

/**
 * How a plate printed by object spaces each pair, from `apart` (the clearance radius and the safety) and each object's
 * reach as the check counts it (`reaches`). The check holds a pair to the radius plus the reach of the one printed
 * later, and the order comes after the layout, so a pair keeps the radius plus the larger of its two reaches. The nest
 * grows each outline by its own share, so a pair keeps the sum of two shares, and either mode keeps that much: with
 * `farthest` every share is half of `apart` plus half the farthest reach, with `own` half of `apart` plus the object's
 * own reach. `own` packs plain objects closer, `farthest` keeps two objects that both reach far no further apart than
 * the farther one needs, so an arrange tries both when they differ (byObjectSpacingModes). `apartMm` goes to the nest,
 * `extra` is each object's own share past half of it.
 */
export function byObjectSpacing(apart: number, reaches: readonly number[], mode: ByObjectSpacingMode = 'farthest'): { apartMm: number; extra: number[] } {
  const r = reaches.map((v) => Math.max(0, v))
  const far = Math.max(0, ...r)
  return mode === 'own' ? { apartMm: apart, extra: r } : { apartMm: apart + far, extra: r.map(() => 0) }
}

/** The spacing modes worth a nest for these reaches: both when some objects reach further than others, else one. */
export function byObjectSpacingModes(reaches: readonly number[]): ByObjectSpacingMode[] {
  const r = reaches.map((v) => Math.max(0, v))
  return r.some((v) => v !== r[0]) ? ['own', 'farthest'] : ['farthest']
}

/** The better of two nests of the same plate: more copies placed, then the fuller layout (the nest's own score). */
export function betterNest<T extends NestReply>(a: T, b: T): T {
  if (a.stats.placed !== b.stats.placed) return a.stats.placed > b.stats.placed ? a : b
  return b.stats.utilization > a.stats.utilization + 1e-9 ? b : a
}

/**
 * How far an arrange keeps an object's outline from a zone, mm, for an object whose brim and the like reach `grow` and
 * everything printed `reach`: the nest keeps the larger of its edge spacing and its half spacing (packages/geom/src/
 * nest/place.rs edge_of and half_of), the box packer (`nest` false) the edge spacing. That holds for a gantry lane and
 * the prime tower's room; the printer's keep-out areas keep only the edge spacing, at least the 6 mm gap (`keepOut`).
 */
export function zoneKeep(grow: number, reach: number, gapMm: number, apart = 0, nest = true): number {
  const edge = Math.max(gapMm, reach > 0 ? reach + MARGIN_SAFETY_MM : 0)
  return nest ? Math.max(edge, gapMm / 2, apart / 2, grow > 0 ? grow + MARGIN_SAFETY_MM / 2 : 0) : edge
}

/** The least a part keeps from the printer's keep-out areas by object, mm: the nest's default gap (NestOptions). */
export const KEEP_OUT_GAP_MM = 6

/**
 * How far a part of a finished layout keeps from a zone when the layout moves as a whole (layoutCenterShift): the edge
 * spacing the nest gives the printer's keep-out areas, its reach (`reach`, by object with the skirt round it) and a
 * little more, at least KEEP_OUT_GAP_MM, and its brim's grow when that is more.
 */
export function shiftKeep(grow: number, reach: number): number {
  return Math.max(grow, KEEP_OUT_GAP_MM, reach > 0 ? reach + MARGIN_SAFETY_MM : 0)
}

/** An object of a finished layout: its box on the bed, how far what prints round it reaches, and how far it keeps from a zone. */
export interface LaidOut {
  box: Rect
  reach: number
  keep?: number
}

/**
 * The shift, mm, that moves a finished layout as a whole toward the middle of the bed, the way the nest centers one
 * when nothing stays: in whole `cellMm` steps (the engine's lattice, so its by-object rules see the same rows and
 * columns), no further than keeps every object and its reach on the bed, and none when that would bring an object,
 * grown by its keep, onto one of `zones`, or on a round bed.
 */
export function layoutCenterShift(items: readonly LaidOut[], bed: { widthMm: number; depthMm: number; round?: boolean | undefined }, zones: readonly Rect[] = [], cellMm = 1): [number, number] {
  if (items.length === 0 || bed.round) return [0, 0]
  const along = (size: number, from: (r: Rect) => number, len: (r: Rect) => number): number => {
    const lo = Math.max(...items.map((i) => i.reach - from(i.box)))
    const hi = Math.min(...items.map((i) => size - i.reach - from(i.box) - len(i.box)))
    const mid = (Math.min(...items.map((i) => from(i.box))) + Math.max(...items.map((i) => from(i.box) + len(i.box)))) / 2
    const [min, max] = [Math.min(lo, 0), Math.max(hi, 0)]
    const want = Math.min(max, Math.max(min, size / 2 - mid))
    const whole = Math.round(want / cellMm) * cellMm
    return (whole >= min && whole <= max ? whole : Math.trunc(want / cellMm) * cellMm) || 0
  }
  const shift: [number, number] = [along(bed.widthMm, (r) => r.x, (r) => r.w), along(bed.depthMm, (r) => r.y, (r) => r.h)]
  const meets = items.some((i) => {
    const k = i.keep ?? 0
    const b = { x: i.box.x + shift[0] - k, y: i.box.y + shift[1] - k, w: i.box.w + 2 * k, h: i.box.h + 2 * k }
    return zones.some((z) => b.x < z.x + z.w && z.x < b.x + b.w && b.y < z.y + z.h && z.y < b.y + b.h)
  })
  return meets ? [0, 0] : shift
}

/** The request for `nest.start` or `nest.arrange`. */
export interface NestRequest {
  bed: { widthMm: number; depthMm: number; round?: boolean }
  items: readonly NestItem[]
  /** Objects that stay where they are. */
  fixed: readonly NestItem[]
  /** The printer's excluded areas, in plate coordinates. */
  avoid: readonly Rect[]
  /**
   * How many of `avoid`'s first areas are the printer's own keep-out areas (`KEEP_OUT_KEYS`). Nothing prints in them,
   * so printing by object a part keeps its edge spacing from them, not half the extruder clearance.
   */
  keepOut?: number | undefined
  /** The prime tower's place or room, in plate coordinates: the skirt goes round these. */
  towers: readonly Rect[]
  margins: NestMargins
  gapMm: number
  rotate: boolean
  stepDeg?: number | undefined
  effort?: keyof typeof NEST_BUDGET | undefined
  /** Move the finished layout to the middle of the bed. */
  center: boolean
  /** Printing by object, how pairs are spaced (byObjectSpacing); unset, every pair by the farthest reach. */
  spacing?: ByObjectSpacingMode | undefined
}

/** The problem sx-geom's nest takes, in its own key order, so the same plate always sends the same request. */
export function nestProblem(r: NestRequest) {
  const all = [...r.items, ...r.fixed]
  const spacing = r.margins.apart ? byObjectSpacing(r.margins.apart, all.map((i) => i.apartReach ?? i.reach), r.spacing) : undefined
  const extra = (k: number) => (spacing && (spacing.extra[k] ?? 0) > 0 ? { apartExtra: spacing.extra[k] } : {})
  return {
    // A round bed (a delta) keeps every outline inside its circle, not the circle's box.
    bed: { widthMm: r.bed.widthMm, depthMm: r.bed.depthMm, ...(r.bed.round ? { round: true } : {}) },
    items: r.items.map(({ apartReach: _a, ...i }, k) => ({ ...i, ...extra(k) })),
    fixed: r.fixed.map(({ copies: _c, apartReach: _a, ...f }, k) => ({ ...f, ...extra(r.items.length + k) })),
    // The prime tower's boxes go last: the skirt round the whole print goes round the tower too.
    zones: [...r.avoid, ...r.towers].map((z) => ({ polygons: [rectOutline(z)] })),
    options: {
      gapMm: r.gapMm,
      // Printing by object: the extruder clearance between objects (byObjectSpacing), the bed edge keeping the gap.
      // Sent only when set.
      ...(spacing ? { apartMm: spacing.apartMm } : {}),
      safetyMm: MARGIN_SAFETY_MM,
      rotate: r.rotate,
      rotationStepDeg: r.stepDeg ?? NEST_STEP_DEFAULT,
      skirt: r.margins.skirt,
      ...(r.towers.length > 0 ? { towerZones: r.towers.length } : {}),
      // Printing by object only, where the half spacing is the extruder clearance; by layer the request stays as it was.
      ...(r.margins.apart && r.keepOut ? { keepOutZones: r.keepOut } : {}),
      center: r.center,
      budget: NEST_BUDGET[r.effort ?? 'normal'],
    },
  }
}

/**
 * `problem` with the printer's keep-out areas spaced as any other zone again. Taking them at their edge spacing almost
 * always places at least as many copies; a skirt round the whole print can still leave one over, so a host that has
 * copies over nests this way too and keeps whichever places more (`placesMore`).
 */
export function withoutKeepOut(problem: ReturnType<typeof nestProblem>): ReturnType<typeof nestProblem> {
  const { keepOutZones: _k, ...options } = problem.options as typeof problem.options & { keepOutZones?: number }
  return { ...problem, options }
}

/** Of two replies to the same plate, the one that places more copies; `first` when they place as many. */
export function placesMore<R extends { placements: readonly unknown[] }>(first: R, second: R): R {
  return second.placements.length > first.placements.length ? second : first
}

/** One copy the nest placed: a point p of the object's footprint goes to the turn of p by `angleDeg`, plus `offset`. */
export interface NestPlacement {
  id: string
  copy: number
  angleDeg: number
  offset: [number, number]
}

/** What `nest.arrange` (and each `nest.step`) answers. */
export interface NestReply {
  placements: NestPlacement[]
  leftOver: { id: string; copies: number }[]
  tooLarge: { id: string; withoutMargin: boolean }[]
  stats: { placed: number; wanted: number; passes: number; utilization: number }
}
