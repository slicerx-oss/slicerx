// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A built part checked against its plan: the overall size, each named hole, the feature count, a closed body, the
// thinnest wall the nozzle can print, for a planned hook with a lip a tip that rises and, for a part that holds
// something, a floor. The comparison is pure; the facts about the body come from body-facts.ts. Plans
// wait in a registry under their planId until design.check reads them. Only zod and hook-lip.ts (which imports nothing)
// here, so any package can import the
// plan and result shapes.
import { nameKey, single } from '@slicerx/contracts/feature-name'
import { SIZE_KINDS } from '@slicerx/contracts/size-kind'
import { z } from 'zod'
import { LIP_RISE_MM } from './hook-lip'
import { type FeatureHeights, type LoftSections, type Outline, planDetailFields, sectionsProblem, SQUARE_ENDS_SUGGEST, squareEndsNotes, stackItem } from './plan-detail'

/** The largest size a plan takes, in its own units. */
export const PLAN_SIZE_MAX = 10_000
const size = z.number().finite().positive().max(PLAN_SIZE_MAX)
const text = (max: number) => z.string().trim().min(1).max(max)

/** A planned feature: its name, its operation (kind), its sizes, and what each size measures (kinds) when it says. */
const feature = z
  .object({ name: text(60), kind: text(40).optional(), sizes: z.record(text(40), size), kinds: z.record(text(40), z.enum(SIZE_KINDS)).optional(), on: text(60).optional().describe('The planned feature this one stands on; its height is planned above it') })
  .superRefine((f, ctx) => {
    const sizes = Object.keys(f.sizes)
    for (const k of Object.keys(f.kinds ?? {}))
      if (!sizes.includes(k)) ctx.addIssue({ code: 'custom', path: ['kinds', k], message: `kinds names ${k}, which is not a size of ${f.name}; ${sizes.length ? `its sizes are ${sizes.join(', ')}` : 'it has no sizes'}` })
  })

/** The assumptions a plan is given with; the card keeps one more, its own line for pieces that print together (PRINTS_TOGETHER). */
export const ASSUMPTIONS_MAX = 20
/** The longest assumption line a plan takes. */
export const ASSUMPTION_CHARS = 300
export const assumptionsInput = z.array(text(ASSUMPTION_CHARS)).max(ASSUMPTIONS_MAX)

/** The faces of a piece a plan can name as open, as the piece prints: top and bottom along z, front and back along y, left and right along x. */
export const OPEN_FACES = ['top', 'bottom', 'front', 'back', 'left', 'right'] as const
export type OpenFace = (typeof OPEN_FACES)[number]

/** One piece's open faces: each named once, and never all six. */
const openPiece = z
  .object({
    piece: text(80).describe('The piece: the part itself by its part name, or a piece printInPlace names'),
    faces: z.array(z.enum(OPEN_FACES, { error: (i) => `${JSON.stringify(i.input)} is no face; a face is ${OPEN_FACES.join(', ')}` })).min(1, { error: 'name at least one open face, or leave the piece out of openFaces' }).describe('Its open faces, as it prints: top, bottom, front, back, left or right'),
  })
  .superRefine((o, ctx) => {
    const twice = o.faces.filter((f, i) => o.faces.indexOf(f) !== i)
    if (twice.length) ctx.addIssue({ code: 'custom', path: ['faces'], message: `openFaces names ${[...new Set(twice)].join(', ')} of ${o.piece} more than once; name each open face once` })
    else if (o.faces.length === OPEN_FACES.length) ctx.addIssue({ code: 'custom', path: ['faces'], message: `openFaces names all six faces of ${o.piece} open, which leaves no part; name only the faces meant to be open, such as top for a cup` })
  })

/**
 * The faces meant to be open, by piece, such as the open top of a holder or cup: each piece once. Kept on the plan for
 * later checks to read; a plan without it says nothing about open faces. Which pieces exist is the plan's to say
 * (openFacesProblem).
 */
export const openFacesInput = z
  .array(openPiece)
  .min(1, { error: 'openFaces is empty; leave it out when no face is open' })
  .max(30)
  .superRefine((list, ctx) => {
    const seen = new Set<string>()
    for (const [i, o] of list.entries()) {
      if (seen.has(o.piece)) ctx.addIssue({ code: 'custom', path: [i, 'piece'], message: `openFaces names ${o.piece} more than once; give each piece one entry with all its open faces` })
      seen.add(o.piece)
    }
  })

/**
 * Why a plan's openFaces names a piece the plan does not have, or null: each piece is the part (its part name) or one
 * printInPlace names.
 */
export function openFacesProblem(plan: Pick<PartPlan, 'part' | 'printInPlace' | 'openFaces'>): string | null {
  const pieces = [plan.part, ...(plan.printInPlace || [])]
  const missing = (plan.openFaces ?? []).map((o) => o.piece).filter((p) => !pieces.includes(p))
  if (!missing.length) return null
  return `openFaces: ${missing.join(', ')} ${missing.length === 1 ? 'is no piece' : 'are no pieces'} of this plan; name the part (${plan.part})${plan.printInPlace ? ' or a piece printInPlace names' : ''}`
}

/** The most things a plan names as left out, and the longest one. */
export const LEFT_OUT_MAX = 12
export const LEFT_OUT_CHARS = 60

/**
 * What design.plan's leftOut says to the model: each thing as a noun phrase with no reason, so the reply's card can
 * list it and a later step can add it by those words.
 */
export const LEFT_OUT_HELP =
  'The real thing\'s details this part leaves out (too small to print at this size, or not asked for), each a noun phrase with no reason, such as "window panes" or "the weather vane", never "window panes, too small at this scale"; give the reason, if any, in an assumption. Leave it out when nothing is left out'

/**
 * A part as planned before it is built. Every size is in `units`, except a count or an angle among a feature's sizes
 * (the kind its kinds entry states, else kindOf in @slicerx/contracts/size-kind), which no inch plan converts. The
 * app's plan card (design.plan), design.put_plan and design.check share this one shape; the card also needs at least
 * one feature.
 */
export const partPlanSchema = z.object({
  planId: text(64),
  part: text(80),
  units: z.enum(['mm', 'in']),
  /**
   * `kinds` says what a size measures (count, angle or length); a size it leaves out is read by its name (kindOf). Each
   * of its keys names one of the feature's sizes. An empty map is taken and dropped (tidyPlan).
   */
  features: z.array(feature).max(30),
  overall: z.object({ x: size, y: size, z: size }).optional(),
  /** Each row is `count` holes of one diameter (default 1), such as four 3.4 mm motor screw holes. */
  holes: z.array(z.object({ name: text(60), diameter: size, count: z.number().int().positive().max(60).optional().describe('How many holes of this diameter the row stands for; default 1'), recess: z.boolean().optional() })).max(60).optional(),
  assumptions: z.array(text(ASSUMPTION_CHARS)).max(ASSUMPTIONS_MAX + 1),
  questions: z.array(text(200)).max(6),
  /**
   * Marks a print-in-place part: design.check then measures its pieces and the gaps between them. false says the pieces
   * print separately, so the card never reads the plan as print-in-place (printsTogether).
   */
  printInPlace: z
    .union([z.array(text(60)).min(2).max(30), z.literal(false)])
    .optional()
    .describe('Pieces that print assembled and move, by name (such as Lid and Tray, Sun and Planet 1, or Segment 1 to Segment 8); false if they print separately'),
  /** What the part leaves out of the real thing, as noun phrases; the mimir tab's card takes it, design.put_plan leaves it out. */
  leftOut: z.array(text(LEFT_OUT_CHARS)).max(LEFT_OUT_MAX).optional().describe(LEFT_OUT_HELP),
  /** The faces meant to be open (openFacesInput); design.put_plan takes it, the mimir tab's card leaves it out. */
  openFaces: openFacesInput
    .optional()
    .describe('The faces meant to be open, by piece, such as [{ "piece": "Pen cup", "faces": ["top"] }] for a cup open at the top; leave it out when no face is open'),
  /** The detail level and what it holds the plan to (plan-detail.ts): the mimir tab's card takes them, design.put_plan leaves them out. */
  ...planDetailFields,
})
export type PartPlan = z.infer<typeof partPlanSchema>

/** The plan with each empty kinds map left out, so a plan that says nothing about kinds is kept the same as one without them. */
export function tidyPlan<P extends PartPlan>(plan: P): P {
  if (!plan.features.some((f) => f.kinds && !Object.keys(f.kinds).length)) return plan
  return { ...plan, features: plan.features.map(({ kinds, ...f }) => (kinds && Object.keys(kinds).length ? { ...f, kinds } : f)) }
}

export const checkItemSchema = z.object({ name: z.string(), want: z.string(), got: z.string(), pass: z.boolean(), warning: z.string().optional(), where: z.string().optional(), fix: z.string().optional() })
export const checkResultSchema = z.object({ pass: z.boolean(), items: z.array(checkItemSchema), notes: z.array(z.string()).optional(), suggest: z.array(z.string()).optional() })
export type CheckItem = z.infer<typeof checkItemSchema>
export type CheckResult = z.infer<typeof checkResultSchema>

/** What the body is, in mm, as geom.info, geom.faces and geom.measure read it. */
export interface BodyFacts {
  /** The size of the bounds of every part together. */
  size: { x: number; y: number; z: number }
  /** Where the body reaches furthest each way along each axis: a corner at each end, and its part when there are several. */
  reach?: Record<'x' | 'y' | 'z', { lo: SizeEnd; hi: SizeEnd }> | undefined
  /** The round holes found in it, each once. */
  holes: { diameterMm: number }[]
  /**
   * Read only for a plan with recess rows (recesses.ts): the blind openings on any face, flat or curved, each round (its
   * width the diameter) or a slit (width across, length along), with its depth. Absent when not read.
   */
  recesses?: { round: boolean; widthMm: number; lengthMm: number; depthMm: number }[] | undefined
  /**
   * Read only for a plan with a color band (colorBands): each part's painted regions, by filament slot, with the plain
   * color word of that filament (null when the filament colors are not known) and the height each spans, with the
   * part's own height range, mm. Absent when not read.
   */
  painted?: PaintedRegion[] | undefined
  /** The plan's band colors as plain color words, by the color the plan gives (null for a word that names no color). */
  bandColors?: Record<string, string | null> | undefined
  /** The steps in its history that shape it (paint and suppressed steps left out). */
  features: number
  /** Those steps' names, in order, when known: with no step tagged, a planned feature is matched to the steps named for it. */
  steps?: string[] | undefined
  /** For each of those steps, the planned feature it was tagged with when it was built (the tools' feature), or null. */
  tags?: (string | null)[] | undefined
  /** Those steps' ids, in order (slicerx_design_edit_step takes a step by id; an index counts paint and suppressed steps too). */
  stepIds?: string[] | undefined
  /** Those of the steps that built nothing as the design is now, by their place in steps: broken, or skipped after one. */
  unbuilt?: { at: number; state: 'broken' | 'skipped' }[] | undefined
  /** The planned features a change of a live step carried out (its edits: a tilt or a move design.edit_step applied), by name. */
  edited?: string[] | undefined
  /** The paint steps tagged with a planned feature (the paint tool's feature), each with its step name. */
  paintTags?: { feature: string; step: string }[] | undefined
  /** The paint steps tagged with no planned feature, each with its id and step name, for the hint to tag one. */
  paintUntagged?: { id: string; step: string }[] | undefined
  /** Each loft step's sections and the feature it was tagged with, read so a display plan's curved bodies are held to change along their length. */
  lofts?: LoftSections[] | undefined
  /** Each tagged feature's outline from its steps (featureOutlines), by its name in lower case, read so a display plan's flat levels built all square get a note. */
  outlines?: Record<string, Outline> | undefined
  /** The size of each part's bounds, when the design has more than one (a lid laid flat beside its base). */
  parts?: { x: number; y: number; z: number }[] | undefined
  /** Each part's box, filament slot and name, and whether it has color paint, when the design has more than one part. */
  partBoxes?: PartBox[] | undefined
  /** Each tagged feature's height range in mm (rangeOf over its steps), by its name in lower case; `loose` when a step gave only a bound. */
  featureHeights?: FeatureHeights | undefined
  /** True when every part is closed. */
  watertight: boolean
  /** What keeps it from being closed, when it is not: "5 edges where more than two faces meet". */
  openWhy?: string | undefined
  /** The thinnest wall, or null when it was not measured. */
  minWallMm: number | null
  /** Why the wall was not measured, when that was on purpose: "part too dense" past the measuring budget. */
  minWallWhy?: string | undefined
  /**
   * The thinnest reading under twice the nozzle taken within two nozzle widths of a sharp outward edge or a point (the
   * rim of a flared body cut flat at a line, a pointed end), where its ray started, when it is thinner than
   * minWallMm. minWallMm leaves such readings out: the taper of an edge is not a wall.
   */
  minWallTip?: { mm: number; at: [number, number, number] } | undefined
  /** Where the thinnest wall (minWallMm) is: a point in the middle of the wall, mm, and its part when it is named (partNamed). */
  minWallAt?: { part?: string; at: [number, number, number] } | undefined
  /**
   * When the thinnest wall is under the floor: every other part whose own thinnest wall is under it too, thinnest first,
   * each with its reading, a point in it and its part when it is named (partNamed).
   */
  minWallOthers?: { mm: number; at: [number, number, number]; part?: string }[] | undefined
  /** The pieces and the gaps between them, read only for a print-in-place plan. */
  fit?: FitFacts | undefined
  /** Why the gaps were not measured, when the fit check failed. */
  fitWhy?: string | undefined
  /**
   * Read for a plan whose pieces neither move nor print together, on a design of two or more bodies: the gap a printer
   * keeps open (half the nozzle), how many bodies there are, and each gap above 0 and under it, in words (seat.ts
   * looseText). Pieces a thread step marks as moving are left out.
   */
  loose?: { keepMm: number; bodies: number; gaps: string[] } | undefined
  /**
   * Read only for a plan with a hook and a lip (hasHookLip), from the part's upright stem (hook-lip.ts): how far the
   * hook's tip rises above the hook's lowest point toward its end, in mm, or null when nothing reaches out past the
   * stem. Absent when it was not read, or when the part has no upright round stem to read a hook from.
   */
  hookTipRiseMm?: number | null | undefined
  /** Read only for a plan that sets a floor (plannedFloor): where the cavity opens through each part's bottom. */
  floor?: FloorFacts | undefined
}

/**
 * Each part's floor, as holder-floor.ts reads it from the mesh: the height of its lowest face and the openings through
 * it, holes no wider than the plan's widest (plannedHoleMm) left out.
 */
export interface FloorFacts {
  plannedHoleMm: number
  parts: { name?: string | undefined; faceZ: number; openings: { from: V3; to: V3; alongMm: number; acrossMm: number }[] }[]
}

type V3 = [number, number, number]

/** The smallest gaps moving pieces keep, per side, from the fit rule for this printer and material. */
export interface FitLimits {
  /** Between side walls. */
  sideMm: number
  /** Between a face and the one printed over it. */
  verticalMm: number
  material: string
  nozzleMm: number
  layerHeightMm: number
}

/** A gap between two bodies, as the engine's fit check (fit.check) finds it. */
export interface FitGap {
  /** The two bodies, by index into FitFacts.bodies. */
  bodies: [number, number]
  /** fused: they touch or overlap; apart: a gap at least the limit, the closest of two pieces. */
  kind: 'horizontal' | 'vertical' | 'fused' | 'apart'
  gapMm: number
  limitMm: number
  from: V3
  to: V3
  /** Where a touch is, in words, such as "on the top face of Tray". */
  where?: string | undefined
  /** Which way the gap runs: xy between side walls, z above and below. */
  direction: 'xy' | 'z'
  /** A gap above or below under a flat bottom face, over a level top face (one as narrow as a rail counts): no facet allowance. */
  flat?: true | undefined
}

/** The bodies of a design and the gaps between them. */
export interface FitFacts {
  limits: FitLimits
  /**
   * Each body, with the part it is in, the name it goes by and its part's name; `array` when an array of separate
   * copies made its part (n 2 and up) or copied it (n 1), with the name of the part copied; `box`, its bounds in mm
   * as the engine read them, when known.
   */
  bodies: { part: number; name: string; partName?: string | undefined; array?: { of: string; n: number } | undefined; box?: { min: readonly number[]; max: readonly number[] } | undefined }[]
  /** Bodies that touch print as one piece: how many separate pieces print. */
  pieces: number
  /** Touches and gaps under the limits, then the closest gap of each two pieces within NEAR_MM. */
  gaps: FitGap[]
}

/** Pieces of a print-in-place part this far apart or more do not meet: it is a kit of parts, not one assembly. */
export const NEAR_MM = 2

const MM_PER_IN = 25.4
/** Overall sizes pass within 0.2 mm or 1 percent, whichever is larger. */
const SIZE_MM = 0.2
const SIZE_SHARE = 0.01
/**
 * A display or fine plan's overall size passes within 1 mm or 5 percent, whichever is larger, with a warning past the
 * tight tolerance: a model of a real thing is held to its looks, not a fit, and a smooth loft bulges a little between its
 * sections. A miss that size is not worth a plan change.
 */
const DISPLAY_SIZE_MM = 1
const DISPLAY_SIZE_SHARE = 0.05
/** Each named hole's diameter passes within 0.1 mm. */
const HOLE_MM = 0.1

/** The nozzle walls are held to when the printer's is unknown or not a size. */
export const DEFAULT_NOZZLE_MM = 0.4

const mm = (v: number): string => `${Math.round(v * 100) / 100} mm`
const r2 = (v: number): number => Math.round(v * 100) / 100

/** The thinnest wall a nozzle prints reliably: two lines side by side. design.check holds the body to it, and a plan's walls and pins are raised to it (plan-floors.ts). */
export const minWallFor = (nozzleMm: number): number => 2 * nozzleMm

/** A nozzle diameter to hold walls to: the one given when it is a positive finite number, else 0.4 mm. */
export function nozzleOr(v: unknown): number {
  return typeof v === 'number' && Number.isFinite(v) && v > 0 ? v : DEFAULT_NOZZLE_MM
}

type SizeOk = (got: number, want: number) => boolean
const tightOk: SizeOk = (got, want) => Math.abs(got - want) <= Math.max(SIZE_MM, SIZE_SHARE * want)
const displayOk: SizeOk = (got, want) => Math.abs(got - want) <= Math.max(DISPLAY_SIZE_MM, DISPLAY_SIZE_SHARE * want)

/**
 * A part's name as the check's places give it: none for a design of one part, where it says nothing, or for a part
 * that still has the name every new body gets ("Body", "Body 2"), which says nothing either.
 */
export const partNamed = (name: string | undefined, parts: number): string | undefined => (parts > 1 && name?.trim() && !/^Body(?: \d+)?$/.test(name.trim()) ? name.trim() : undefined)

/** One end of the body along an axis: a corner there, mm, and the part it is on when it is named (partNamed). */
export interface SizeEnd {
  at: [number, number, number]
  part?: string
}

/** Where a failed overall size is off, one axis: its size against the plan's and the corners at its two ends. */
export const SIZE_WHERE = (axis: string, got: number, want: number, lo: SizeEnd, hi: SizeEnd): string =>
  `Along ${axis} it is ${r2(got)} mm against the plan's ${r2(want)} mm, from (${lo.at.map(r2).join(', ')}) mm${lo.part ? ` on ${lo.part}` : ''} to (${hi.at.map(r2).join(', ')}) mm${hi.part ? ` on ${hi.part}` : ''}.`

/** A part's box in the design, mm, with its filament slot, its name and whether any of it is painted in color. */
export interface PartBox {
  name: string
  slot: number
  painted: boolean
  min: [number, number, number]
  max: [number, number, number]
}

/** A part whose footprint is at most this share of the part under it is small beside it. */
export const SMALL_SHARE = 0.25
/** A part sits on another when its bottom is within this of the other's top, or below it and above the other's bottom, mm. */
export const SITS_MM = 0.2

/**
 * The note for a small part in the same filament as the part it sits on, which hides it in the views and the print.
 * A part with no name of its own (partNamed: the name a new body gets) is said in words instead.
 */
export const SAME_FILAMENT = (part: string | undefined, on: string | undefined, slot: number): string =>
  `${part ?? 'A small part'} is the same filament (${slot}) as ${on ? `${on}, which it sits on` : 'the part it sits on'}, so it will hardly show. Give it another filament, or paint ${on ?? 'that part'} under it.`

/** What a follow-up's check that fails only on items failing before the change says: the change did not cause them. */
export const FAILED_BEFORE_SAY = 'These items failed before this change too, so the change did not cause them. Keep the change, do not undo it, and say in one line which item was already open; make whatever else the person asked for.'

/** What a passing display check's summary says of its notes, so the reply passes them on (they are not failures). */
export const NOTES_SAY = (notes: readonly string[]): string => `Say this in the reply too, as a suggestion: ${notes.map((n) => n.replace(/[.\s]+$/, '')).join('; ')}`

/**
 * The small parts of a display or fine model in the same filament as the part they sit on (sameFilament), one note
 * each: a white boat on a white deck vanishes in the views. "Sits on": the part's bottom is no lower than the other's
 * bottom and no higher than SITS_MM over its top, and the middle of its footprint is over the other's footprint. Of
 * the parts it could sit on, the one with the highest top is taken. "Small": its footprint (x by y) is at most
 * SMALL_SHARE of that part's. A part painted in color, or one it sits on that is, is left out: the paint may well be
 * the contrast. Never a failed item, only notes beside the check.
 */
export function sameFilament(boxes: readonly PartBox[]): string[] {
  const area = (b: PartBox) => Math.max(0, b.max[0] - b.min[0]) * Math.max(0, b.max[1] - b.min[1])
  return boxes.flatMap((a, i) => {
    const cx = (a.min[0] + a.max[0]) / 2
    const cy = (a.min[1] + a.max[1]) / 2
    const under = boxes
      .filter((b, j) => j !== i && a.min[2] >= b.min[2] && a.min[2] <= b.max[2] + SITS_MM && a.max[2] > b.max[2] - SITS_MM && cx >= b.min[0] && cx <= b.max[0] && cy >= b.min[1] && cy <= b.max[1])
      .sort((p, q) => q.max[2] - p.max[2])[0]
    if (!under || a.slot !== under.slot || a.painted || under.painted) return []
    if (area(a) > SMALL_SHARE * area(under)) return []
    return [SAME_FILAMENT(partNamed(a.name, boxes.length), partNamed(under.name, boxes.length), a.slot)]
  })
}

/**
 * Whether color is in play for a part: the design already uses it (parts on more than one filament, or color paint on
 * any part). A build from a request that never asked for color is one default filament with no color planning, and
 * the color comes when the person asks for it, so what the plan says does not count here.
 */
export function colorInPlay(boxes: readonly PartBox[]): boolean {
  return new Set(boxes.map((b) => b.slot)).size > 1 || boxes.some((b) => b.painted)
}

/** Whether a size matches axis by axis, x and y swapped passing (turned on the bed), with a note on a swap. */
function sizeMatch(got: number[], want: number[], sizeOk: SizeOk = tightOk): { pass: boolean; note: string } {
  if (want.every((w, k) => sizeOk(got[k]!, w))) return { pass: true, note: '' }
  if (sizeOk(got[1]!, want[0]!) && sizeOk(got[0]!, want[1]!) && sizeOk(got[2]!, want[2]!)) return { pass: true, note: ' (x and y swapped: turned on the bed, it prints the same)' }
  const [gs, ws] = [[...got].sort((a, b) => a - b), [...want].sort((a, b) => a - b)]
  return { pass: false, note: ws.every((w, k) => sizeOk(gs[k]!, w)) ? ' (same size, axes swapped: rotate it)' : '' }
}

// words a step's own name carries whatever it builds ("Sketch extrude 5 mm"), which say nothing about the feature
const STEP_WORDS = new Set(['sketch', 'extrude', 'revolve', 'pull', 'push', 'step', 'copies', 'shape', 'new', 'join', 'the', 'and', 'for', 'with', 'four', 'two', 'three', 'six', 'eight', 'all', 'each'])

/** The words of a name that tell features apart: lower case, three letters or more, no numbers, plurals made single. */
function nameWords(name: string): Set<string> {
  return new Set(name.toLowerCase().split(/[^a-z0-9]+/).filter((w) => w.length >= 3 && !/^\d/.test(w) && !STEP_WORDS.has(w)).map(single))
}

export { nameKey }

/** A planned feature kind that leans features already built (a tilt, a lean, a rake, a rotation). */
const TILT_KIND = /\b(?:tilt|lean|rake|raking|rotat)/i
/** A planned feature kind that moves features already built (a move, a shift). */
const MOVE_KIND = /\b(?:move|shift)/i

/**
 * The edit a planned feature of this kind is, when it changes features already built rather than adding a part of its
 * own: a tilt or a move, as design.edit_step applies them; null for any other kind.
 */
export function changeEdit(kind: string | undefined): 'tilt' | 'move' | null {
  if (!kind) return null
  return TILT_KIND.test(kind) ? 'tilt' : MOVE_KIND.test(kind) ? 'move' : null
}

const steps = (n: number): string => `${n} step${n === 1 ? '' : 's'}`

/**
 * The hint that names an untagged step, a shaping or a paint step, by `step` (its id in quotes, or its place) and
 * `name`, with `which` the planned feature, or features, to tag it with.
 */
export const untaggedStepHint = (step: string, name: string, which: string): string => `step ${step} ("${name}") is untagged: set its feature to ${which} with slicerx_design_edit_step`

/**
 * The planned features against the steps that built them. Each modeling tool takes the planned feature its step builds
 * (feature), recorded on the step as its tag. A feature may take several steps (four standoffs, five port cutouts), so
 * more steps than features is fine as long as each feature has a step tagged with its name (case, punctuation and
 * plurals aside). A step with no tag is finishing work, such as a fillet, and never stands in for a missing feature. A
 * history with no tag at all (a client that does not pass feature) is matched by step names instead: a step goes to the
 * feature its name shares the most words with (on a tie, the feature with fewer words left over), and a step whose name
 * matches no feature stands for none. Fewer steps than features, or a feature left with none, fails by name. A planned
 * change to features already built (a tilt or a move, by its kind: changeEdit) needs no step of its own: it counts as
 * built once design.edit_step applied that change to a step after the plan named it (the step's edits).
 */
function featureItem(features: string[], body: BodyFacts, read: Bands = { painted: new Map(), why: new Map() }): CheckItem {
  const bands = withPaintSteps(features, body, read)
  const n = features.length
  const m = body.features
  // a change to features already built (a tilt or a move design.edit_step applied for it) builds no step of its own
  const edited = new Set((body.edited ?? []).map(nameKey))
  // a color band painted where and as the plan says needs no step that shapes it, nor does such a change
  const done = (f: string): boolean => bands.painted.has(f) || edited.has(nameKey(f))
  const shaped = n - features.filter(done).length
  const paintedNote = features.filter((f) => bands.painted.has(f)).map((f) => `; ${f} ${bands.painted.get(f)}`).join('')
  const unpaintedNote = features.filter((f) => bands.why.has(f)).map((f) => `; ${f}: ${bands.why.get(f)}`).join('')
  // an untagged paint step goes with a planned band that is not painted as planned, else with a missing feature it
  // shares a word with: the paint was applied without its feature (paint.apply's feature), so say to tag it
  const paintHintsFor = (missing: string[]): string[] => {
    const quote = (fs: string[]) => (fs.length === 1 ? `"${fs[0]}"` : `one of ${fs.map((f) => `"${f}"`).join(', ')}`)
    const unbanded = missing.filter((f) => bands.why.has(f))
    return (body.paintUntagged ?? []).flatMap((p) => {
      const sw = nameWords(p.step)
      const best = unbanded.length ? unbanded : missing.filter((f) => [...nameWords(f)].some((w) => sw.has(w)))
      return best.length ? [untaggedStepHint(`"${p.id}"`, p.step, quote(best))] : []
    })
  }
  if (m < shaped) {
    const early = paintHintsFor(features.filter((f) => !done(f)))
    return { name: 'feature count', want: String(n), got: `${steps(m)} for ${n} planned features${paintedNote ? `, ${n - shaped} of them painted bands` : ''}${unpaintedNote}${early.length ? `; ${early.join('; ')}` : ''}`, pass: false }
  }
  // nothing known about the steps but their count
  if (!body.steps) return { name: 'feature count', want: String(n), got: String(m), pass: true }
  const per = features.map(() => 0)
  const tagged = (body.tags ?? []).some((t) => typeof t === 'string' && t.trim() !== '')
  const unbuilt = new Map((body.unbuilt ?? []).map((u) => [u.at, u.state]))
  // a planned feature whose tagged step built nothing, by name key: that step's place and state
  const downs = new Map<string, { at: number; state: 'broken' | 'skipped' }>()
  const loose: string[] = []
  let untagged = 0
  // untagged steps by their place in the history (1 based), for the hint to tag one rather than build it again
  const bare: number[] = []
  if (tagged) {
    const keys = features.map(nameKey)
    body.steps.forEach((_, i) => {
      const t = body.tags?.[i]
      if (typeof t !== 'string' || !t.trim()) bare.push(i + 1)
    })
    ;(body.tags ?? []).slice(0, body.steps.length).forEach((t, i) => {
      if (typeof t !== 'string' || !t.trim()) return void untagged++
      const key = nameKey(t)
      // a step that built nothing (broken, or skipped after a broken step) builds no feature
      const down = unbuilt.get(i)
      if (down) {
        if (keys.includes(key) && !downs.has(key)) downs.set(key, { at: i, state: down })
        return
      }
      let hit = false
      keys.forEach((k, j) => {
        if (k !== key) return
        per[j]!++
        hit = true
      })
      if (!hit && !loose.includes(t)) loose.push(t)
    })
    untagged += Math.max(0, body.steps.length - (body.tags?.length ?? 0))
  } else {
    const fw = features.map(nameWords)
    for (const [i, step] of body.steps.entries()) {
      if (unbuilt.has(i)) continue
      const sw = nameWords(step)
      let best = -1
      let bestShared = 0
      let bestLeft = Infinity
      fw.forEach((w, k) => {
        const shared = [...sw].filter((x) => w.has(x)).length
        const left = w.size - shared
        if (shared > bestShared || (shared > 0 && shared === bestShared && left < bestLeft)) [best, bestShared, bestLeft] = [k, shared, left]
      })
      if (best >= 0) per[best]!++
      else loose.push(step)
    }
  }
  const missing = features.filter((f, k) => per[k] === 0 && !done(f))
  const groups = per.map((c, k) => (c > 1 ? `${features[k]} ${c}` : '')).filter(Boolean)
  const want = tagged ? `${n} features, each built by a step tagged with its name` : `${n} features, each built by one or more steps`
  const painted = features.filter((f, k) => per[k] === 0 && bands.painted.has(f)).map((f) => `; ${f} ${bands.painted.get(f)}`).join('')
  if (!missing.length) return { name: 'feature count', want, got: `${m} steps for ${n} features${groups.length ? ` (${groups.join(', ')})` : ''}${painted}`, pass: true }
  // a band the plan names that is neither built nor painted as planned says what paint was read
  const unpainted = missing.filter((f) => bands.why.has(f)).map((f) => `; ${f}: ${bands.why.get(f)}`).join('')
  const quoted = loose.map((s) => `"${s}"`).join(', ')
  // an untagged step whose name shares a word with a missing feature is likely that feature: say to tag it
  // an untagged step named like a missing feature is likely that feature: one hint per step, naming the feature it
  // shares the most words with, or each of those that tie, and the step by id (an index would count paint and
  // suppressed steps, which the shaping steps here leave out)
  const hints = tagged
    ? bare.flatMap((i) => {
        const sw = nameWords(body.steps![i - 1]!)
        const shared = missing.map((f) => [...nameWords(f)].filter((w) => sw.has(w)).length)
        const most = Math.max(0, ...shared)
        if (!most) return []
        const best = missing.filter((_, k) => shared[k] === most)
        const id = body.stepIds?.[i - 1]
        const which = best.length === 1 ? `"${best[0]}"` : `one of ${best.map((f) => `"${f}"`).join(', ')}`
        return [untaggedStepHint(id ? `"${id}"` : String(i), body.steps![i - 1]!, which)]
      })
    : []
  const paintHints = paintHintsFor(missing)
  const allHints = [...hints, ...paintHints]
  // a feature tagged only on steps that built nothing is named with the step, not as never built
  const none = missing.filter((f) => !downs.has(nameKey(f)))
  const downNote = missing
    .filter((f) => downs.has(nameKey(f)))
    .map((f) => {
      const x = downs.get(nameKey(f))!
      const id = body.stepIds?.[x.at]
      return `; ${f} is not built: its step ${id ? `"${id}" ` : ''}(${body.steps![x.at]}) ${x.state === 'broken' ? 'is broken' : 'did not run, after a broken step'}`
    })
    .join('')
  const got = tagged
    ? `${m} steps${none.length ? `, none tagged for ${none.join(', ')}` : ''}${downNote}${loose.length ? `; tagged for ${quoted}, which the plan does not have` : ''}${untagged ? `; ${untagged} untagged ${untagged === 1 ? 'step is' : 'steps are'} finishing work` : ''}${allHints.length ? `; ${allHints.join('; ')}` : ''}`
    : `${m} steps, none for ${missing.join(', ')}${loose.length ? `; ${quoted} match${loose.length === 1 ? 'es' : ''} no planned feature` : ''}; pass feature on each step to tie it to the plan${paintHints.length ? `; ${paintHints.join('; ')}` : ''}`
  return { name: 'feature count', want, got: `${got}${unpainted}`, pass: false }
}

/**
 * The bands read from the paint, with each feature a paint step was tagged for counted as painted by that step, as a
 * shaping step tagged for a feature counts as built. A band the paint reads as planned keeps what was read.
 */
function withPaintSteps(features: string[], body: BodyFacts, bands: Bands): Bands {
  if (!body.paintTags?.length) return bands
  const painted = new Map(bands.painted)
  const why = new Map(bands.why)
  for (const f of features) {
    if (painted.has(f)) continue
    const by = body.paintTags.filter((t) => nameKey(t.feature) === nameKey(f))
    if (!by.length) continue
    painted.set(f, `painted by ${by.map((t) => `"${t.step}"`).join(', ')}`)
    why.delete(f)
  }
  return { painted, why }
}

/** A painted region of one filament on one part, as body facts read it, mm. */
export interface PaintedRegion {
  part: number
  slot: number
  /** The filament's plain color word (black, white, red...), or null when the filament colors are not known. */
  color: string | null
  fromMm: number
  toMm: number
  /** The part's own lowest and highest point. */
  partFromMm: number
  partToMm: number
}

/** The plan's color bands that were painted as planned (with what was read), and why each other one was not. */
interface Bands {
  painted: Map<string, string>
  why: Map<string, string>
}

/** A painted band's ends may be this far off the planned ones, mm, or BAND_SHARE of its planned height if more. */
const BAND_MM = 1
const BAND_SHARE = 0.2

const BAND_WORDS = new Set(['band', 'stripe'])
const LOW_WORDS = new Set(['from', 'bottom', 'base', 'low', 'lower', 'start', 'min', 'above'])
const HIGH_WORDS = new Set(['to', 'top', 'high', 'upper', 'end', 'max', 'below'])
const BAND_THICK_WORDS = new Set(['height', 'thickness', 'tall'])

/**
 * The plan's color bands: a feature named or of a kind that is a band or a stripe (or of a paint kind), with the
 * color the plan gives it and the heights it runs between, in mm, as its sizes say: its low and high edge (from and
 * to, bottom and top), one edge and its height, or below or above a height (to the part's bottom or top).
 */
export function colorBands(plan: PartPlan): { name: string; color: string | undefined; lo: number | 'bottom' | undefined; hi: number | 'top' | undefined }[] {
  const scale = plan.units === 'in' ? MM_PER_IN : 1
  const colors = new Map(Object.entries(plan.colors ?? {}).map(([k, v]) => [nameKey(k), v]))
  return plan.features.flatMap((f) => {
    const named = [...nameWords(f.name), ...nameWords(f.kind ?? '')]
    if (!named.some((w) => BAND_WORDS.has(w)) && !nameWords(f.kind ?? '').has('paint')) return []
    let lo: number | 'bottom' | undefined
    let hi: number | 'top' | undefined
    let thick: number | undefined
    for (const [key, v] of Object.entries(f.sizes)) {
      const w = key.toLowerCase().split(/[^a-z]+/).filter(Boolean)
      const mmV = v * scale
      if (w.includes('below')) [lo, hi] = [lo ?? 'bottom', mmV]
      else if (w.includes('above')) [lo, hi] = [mmV, hi ?? 'top']
      else if (w.some((x) => LOW_WORDS.has(x))) lo = mmV
      else if (w.some((x) => HIGH_WORDS.has(x))) hi = mmV
      else if (w.some((x) => BAND_THICK_WORDS.has(x))) thick = mmV
    }
    if (thick !== undefined && typeof lo === 'number' && hi === undefined) hi = lo + thick
    if (thick !== undefined && typeof hi === 'number' && lo === undefined) lo = hi - thick
    return [{ name: f.name, color: colors.get(nameKey(f.name)), lo, hi }]
  })
}

/**
 * Each color band of the plan against the paint read on the part: met when a painted region (or regions of one
 * filament on one part whose heights overlap) is the band's color and runs between its planned heights, each end
 * within BAND_MM or BAND_SHARE of its height. A band with no color or no heights in the plan, or paint of another color
 * or at another height, is not met, and the feature count holds it to a step as any other feature.
 */
function paintedBands(plan: PartPlan, body: BodyFacts): Bands {
  const out: Bands = { painted: new Map(), why: new Map() }
  if (!body.painted) return out
  for (const band of colorBands(plan)) {
    const want = band.color === undefined ? undefined : body.bandColors?.[band.color]
    if (band.color === undefined) {
      out.why.set(band.name, 'the plan gives it no color')
      continue
    }
    if (band.lo === undefined || band.hi === undefined) {
      out.why.set(band.name, 'the plan gives it no height range')
      continue
    }
    // regions of one filament on one part, and runs of them whose heights overlap
    const runs: PaintedRegion[] = []
    const groups = new Map<string, PaintedRegion[]>()
    for (const r of body.painted) groups.set(`${r.part}:${r.slot}`, [...(groups.get(`${r.part}:${r.slot}`) ?? []), r])
    for (const g of groups.values()) {
      const sorted = [...g].sort((a, b) => a.fromMm - b.fromMm)
      runs.push(...sorted)
      let cur: PaintedRegion | undefined
      for (const r of sorted) {
        if (cur && r.fromMm <= cur.toMm) cur = { ...cur, toMm: Math.max(cur.toMm, r.toMm) }
        else {
          if (cur) runs.push(cur)
          cur = { ...r }
        }
      }
      if (cur) runs.push(cur)
    }
    const fits = (r: PaintedRegion): boolean => {
      const lo = band.lo === 'bottom' ? r.partFromMm : (band.lo as number)
      const hi = band.hi === 'top' ? r.partToMm : (band.hi as number)
      const tol = Math.max(BAND_MM, BAND_SHARE * Math.abs(hi - lo))
      return Math.abs(r.fromMm - lo) <= tol && Math.abs(r.toMm - hi) <= tol
    }
    const words = (r: PaintedRegion): string => `painted ${r.color ?? `filament ${r.slot} (color not known)`} from ${r2(r.fromMm)} to ${r2(r.toMm)} mm`
    const hit = want ? runs.find((r) => r.color === want && fits(r)) : undefined
    if (hit) {
      out.painted.set(band.name, words(hit))
      continue
    }
    const planned = `${band.color} from ${band.lo === 'bottom' ? 'the bottom' : `${r2(band.lo as number)} mm`} to ${band.hi === 'top' ? 'the top' : `${r2(band.hi as number)} mm`}`
    const seen = [...groups.values()].flat().map(words)
    out.why.set(band.name, `planned ${planned}${want === null ? ` ("${band.color}" names no color the check knows)` : ''}; ${seen.length ? seen.slice(0, 4).join(', ') : 'no paint'}`)
  }
  return out
}

/** The words of a plan's feature names, kinds and size names: "Soft lip", "lip_height" and "curved hook" give soft, lip, height, curved and hook. */
function planWords(plan: PartPlan): Set<string> {
  const words = plan.features.flatMap((f) => [f.name, f.kind ?? '', ...Object.keys(f.sizes)])
  return new Set(words.flatMap((w) => w.toLowerCase().split(/[^a-z]+/)).filter(Boolean).map(single))
}

/** Whether a plan has a hook with a lip: a hook in its features and a lip in their names, kinds or sizes. */
export function hasHookLip(plan: PartPlan): boolean {
  const words = planWords(plan)
  return words.has('hook') && words.has('lip')
}

/** A size key's words that say it is a thickness and nothing else: bottom_thickness, floor, floor_mm. */
const THICK_WORDS: ReadonlySet<string> = new Set(['thickness', 'thick', 'solid', 'closed', 'mm'])
/** The words a wall thickness may have: wall, wall_thickness, side_wall. */
const WALL_WORDS: ReadonlySet<string> = new Set(['wall', 'walls', 'side', ...THICK_WORDS])
/** The words a cavity's depth may have besides depth: depth, cavity_depth, inner_depth, well_depth. */
const CAVITY_WORDS: ReadonlySet<string> = new Set(['cavity', 'inner', 'inside', 'interior', 'well', 'pocket', 'cup', 'bowl'])
/** The words of a part's height: height, overall_height, body_height, outer_height. */
const HEIGHT_WORDS: ReadonlySet<string> = new Set(['overall', 'total', 'outer', 'body'])
/** The feature kinds that hollow a part: a cut, pocket, shell or hollow. */
const HOLLOWS = /\b(?:cut|pocket|shell|hollow)\b/i
/**
 * The least share of the part's height a cavity runs down into it to set a floor: a cup, planter or tray is mostly
 * cavity, its floor thinner than the cavity is deep, while a blind cut a millimeter or two deep leaves a solid part.
 */
const CAVITY_SHARE = 0.5

/** The floor a plan sets, in mm, and the size that sets it, as the floor item says it. */
export interface PlannedFloor {
  mm: number
  /** The size's key (bottom_thickness), or the cavity's depth under the part's height. */
  from: string
}

/**
 * The floor a plan sets for a part that holds something, read from its sizes and kinds alone, never from its words:
 * a size named for the floor or bottom and nothing else but its thickness (floor, bottom, bottom_thickness; base only
 * as base_thickness) in a plan with a wall (a size named wall, or a shell or hollow feature), or a cut, pocket or shell
 * feature with a depth (depth, cavity_depth, well_depth) less than the part's height (overall z, else its largest
 * height size) and at least CAVITY_SHARE of it, whose floor is the difference. A cut that gives its own height (a row
 * of window slits, a slot) runs into a side, its depth across the part, so it sets no floor. Null when the plan sets
 * no floor: a tube or spout open at both ends, a plate with a base, a box that names no floor, blind slits or recesses
 * in a side. Inch sizes are read in mm.
 */
export function plannedFloor(plan: Pick<PartPlan, 'units' | 'features' | 'overall'>): PlannedFloor | null {
  const scale = plan.units === 'in' ? MM_PER_IN : 1
  const sizes = plan.features.flatMap((f) => Object.entries(f.sizes).map(([key, v]) => ({ key, v, words: keyWords(key), kind: f.kind ?? '' })))
  const only = (words: readonly string[], allowed: ReadonlySet<string>): boolean => words.every((w) => allowed.has(w))
  const walled = sizes.some((s) => s.words.includes('wall') && only(s.words, WALL_WORDS)) || plan.features.some((f) => /\b(?:shell|hollow)\b/i.test(f.kind ?? ''))
  if (walled)
    for (const s of sizes) {
      const named = s.words.filter((w) => w === 'floor' || w === 'bottom' || w === 'base')
      if (named.length !== 1 || !only(s.words.filter((w) => w !== named[0]), THICK_WORDS)) continue
      // a base alone is as often a plate under a part as a floor in it
      if (named[0] === 'base' && !s.words.some((w) => w === 'thickness' || w === 'thick')) continue
      return { mm: s.v * scale, from: s.key }
    }
  const tall = plan.overall?.z ?? Math.max(0, ...sizes.filter((s) => s.words.includes('height') && only(s.words.filter((w) => w !== 'height'), HEIGHT_WORDS)).map((s) => s.v))
  for (const f of plan.features) {
    if (!HOLLOWS.test(f.kind ?? '')) continue
    const own = Object.entries(f.sizes).map(([key, v]) => ({ key, v, words: keyWords(key) }))
    // a cut with its own height opens in a side (a row of window slits, a slot): its depth runs across the part
    if (own.some((s) => s.words.includes('height'))) continue
    for (const s of own) {
      if (s.words.at(-1) !== 'depth' || !only(s.words.slice(0, -1), CAVITY_WORDS)) continue
      if (s.v < tall - 1e-6 && s.v >= tall * CAVITY_SHARE) return { mm: (tall - s.v) * scale, from: `${s.key} ${r2(s.v * scale)} mm under the ${r2(tall * scale)} mm height` }
    }
  }
  return null
}

/**
 * The widest hole a plan puts through its part, in mm, so an opening in a floor that is no wider is the plan's own (a
 * planter's drain holes): its holes list, and sizes that name a hole's diameter (hole_diameter, drain_hole_dia, or
 * diameter in a feature whose kind is a hole). 0 for none.
 */
export function plannedHoleMm(plan: Pick<PartPlan, 'units' | 'features' | 'holes'>): number {
  const scale = plan.units === 'in' ? MM_PER_IN : 1
  const listed = (plan.holes ?? []).map((h) => h.diameter)
  const sized = plan.features.flatMap((f) =>
    Object.entries(f.sizes).flatMap(([key, v]) => {
      const words = keyWords(key)
      const across = words.some((w) => w === 'diameter' || w === 'dia')
      const hole = words.some((w) => w === 'hole' || w === 'holes' || w === 'drain') || /\bhole/i.test(f.kind ?? '')
      return across && hole && !words.some((w) => w.startsWith('countersink') || w.startsWith('counterbore') || w === 'head') ? [v] : []
    }),
  )
  return Math.max(0, ...listed, ...sized) * scale
}

/** A floor opening as an item says it: "75.4 mm across, from (-37.7, 0, 0.2) to (37.7, 0, 0.2)". */
const openingWords = (o: FloorFacts['parts'][number]['openings'][number]): string => `${r2(Math.max(o.alongMm, o.acrossMm))} mm across, from ${at(o.from)} to ${at(o.to)}`

/** Openings a floor item names one by one; the rest are counted. */
const NAMED_OPENINGS = 2

/**
 * The floor item of a plan that sets a floor (plannedFloor): the part is closed at the bottom, its cavity opening only
 * where the plan opens it, so a horizontal ray just above the lowest face meets solid between the walls. A miss names
 * the part, the bottom face's height and where the air runs through, as the fit check names a touch.
 */
export function floorItem(floor: PlannedFloor, facts: FloorFacts): CheckItem {
  const want = `closed at the bottom, with the plan's ${mm(floor.mm)} floor (${floor.from}): the cavity opens only where the plan opens it`
  const open = facts.parts.flatMap((p) => p.openings.map((o) => ({ p, o })))
  if (!open.length) {
    const faces = [...new Set(facts.parts.map((p) => r2(p.faceZ)))]
    return { name: 'floor', want, got: `closed: solid across the bottom face at z ${faces.join(', ')}${facts.plannedHoleMm > 0 ? ' (holes up to the planned size aside)' : ''}`, pass: true }
  }
  const named = open.slice(0, NAMED_OPENINGS).map(({ p, o }) => `${p.name ? `${p.name}: ` : ''}the cavity runs through the bottom face at z ${r2(p.faceZ)}, ${openingWords(o)}`)
  const more = open.length - NAMED_OPENINGS
  return {
    name: 'floor',
    want,
    got: `open at the bottom: ${named.join('; ')}${more > 0 ? `; and ${more} more ${more === 1 ? 'opening' : 'openings'}` : ''}. Nothing above or below closes it there; build the floor, or start the cavity ${mm(floor.mm)} above the bottom`,
    pass: false,
  }
}

/**
 * Checks a body against its plan. Inch plans are compared in mm; the tolerances are in mm. The overall size is
 * compared axis by axis, since z is the print height: x and y swapped passes (the part turned on the bed prints the
 * same), and other swaps fail with a note to rotate it. With `holes` in the plan, a hole the plan does not have fails.
 * A nozzle that is not a positive finite number counts as 0.4 mm. A feature's own sizes are never held to the body, so
 * a count or an angle among them (@slicerx/contracts/size-kind) never fails an item, in mm or inches. `together` marks a
 * plan whose pieces print together without printInPlace naming them (printsTogether): its planned gaps are held to
 * `limits` too.
 * A plan with a hook and a lip (hasHookLip) holds the hook's tip to a rise of LIP_RISE_MM when the body's hook was read.
 * A plan that sets a floor (plannedFloor) holds the body's floor, when it was read, to be closed (floorItem).
 */
export function designCheck(plan: PartPlan, body: BodyFacts, nozzleMm: number, limits?: FitLimits, together = false): CheckResult {
  const scale = plan.units === 'in' ? MM_PER_IN : 1
  const nozzle = nozzleOr(nozzleMm)
  const items: CheckItem[] = []

  if (plan.overall) {
    const axes = ['x', 'y', 'z'] as const
    const want = axes.map((a) => plan.overall![a] * scale)
    const inches = plan.units === 'in' ? ` (${axes.map((a) => plan.overall![a]).join(' x ')} in)` : ''
    const whole = sizeMatch(axes.map((a) => body.size[a]), want)
    // parts laid out side by side (a lid flat beside its base) are held to the largest part, the assembled part's size
    const largest = !whole.pass && body.parts && body.parts.length > 1 ? [...body.parts].sort((a, b) => b.x * b.y * b.z - a.x * a.y * a.z)[0]! : undefined
    const part = largest ? sizeMatch(axes.map((a) => largest[a]), want) : undefined
    const got = part?.pass
      ? `${axes.map((a) => r2(largest![a])).join(' x ')} mm, the largest part, with the other ${body.parts!.length === 2 ? 'part' : `${body.parts!.length - 1} parts`} laid out beside it${part.note}`
      : `${axes.map((a) => r2(body.size[a])).join(' x ')} mm${whole.note}`
    const pass = whole.pass || part?.pass === true
    // a display model a little off its planned size passes with a warning, so a smooth loft's bulge costs no plan change
    const looks = plan.detail === 'display' || plan.detail === 'fine'
    const near = !pass && looks ? sizeMatch(axes.map((a) => body.size[a]), want, displayOk) : undefined
    const off = near?.pass ? axes.flatMap((a, k) => (tightOk(body.size[a], want[k]!) ? [] : [`${a} ${r2(body.size[a] - want[k]!) > 0 ? '+' : ''}${r2(body.size[a] - want[k]!)} mm`])) : []
    const warning = near?.pass ? `${off.join(', ')} from the plan, within the ${DISPLAY_SIZE_MM} mm or ${DISPLAY_SIZE_SHARE * 100} percent a ${plan.detail} model is held to; no plan change needed, say it in the reply` : undefined
    // a failed size says, beside the reading, where the body ends along each axis that is off (not for a body that is
    // only turned: its note says to rotate it)
    const reach = body.reach
    const where = !pass && !near?.pass && reach && !whole.note ? axes.flatMap((a, k) => (tightOk(body.size[a], want[k]!) ? [] : [SIZE_WHERE(a, body.size[a], want[k]!, reach[a].lo, reach[a].hi)])).join(' ') : ''
    items.push({ name: 'overall size', want: `${want.map(r2).join(' x ')} mm${inches}`, got, pass: pass || near?.pass === true, ...(warning ? { warning } : {}), ...(where ? { where } : {}) })
  }

  // a recess row is held to the blind openings read on the part, never to its holes
  const holeRows = (plan.holes ?? []).filter((h) => !h.recess)
  const recessRows = (plan.holes ?? []).filter((h) => h.recess)
  const { rows, extra: extraHoles } = matchHoles(holeRows, body.holes, scale)
  for (const { hole, found, surplus } of rows) {
    const want = hole.diameter * scale
    const count = hole.count ?? 1
    const short = count - found.length
    const notes = [...(short > 0 && found.length > 0 ? [`${short} short`] : []), ...(surplus.length ? [`${surplus.length} more than planned`] : [])]
    const all = [...found, ...surplus].map((f) => f.diameterMm)
    const got = all.length ? `${holeSizes(all)} diameter${notes.length ? ` (${notes.join(', ')})` : ''}` : count === 1 ? 'no hole' : 'no holes'
    const pass = short === 0 && surplus.length === 0 && found.every((f) => Math.abs(f.diameterMm - want) <= HOLE_MM)
    items.push({ name: hole.name, want: `${count === 1 ? '' : `${count} x `}${mm(want)} diameter`, got, pass })
  }
  const recessed = recessItems(recessRows, body.recesses, scale)
  items.push(...recessed.items)
  // a round recess in a flat face reads as a hole too: the ones a recess row took are not extra holes
  const extra = [...extraHoles]
  for (const w of recessed.widths) {
    const k = extra.findIndex((h) => Math.abs(h.diameterMm - w) <= HOLE_MM)
    if (k >= 0) extra.splice(k, 1)
  }
  // a plan that lists its holes has no others; one without the list says nothing about holes
  if (plan.holes) for (const h of extra) items.push({ name: `extra hole, ${mm(h.diameterMm)}`, want: 'no hole (not in the plan)', got: `${mm(h.diameterMm)} diameter`, pass: false })

  items.push(featureItem(plan.features.map((f) => f.name), body, paintedBands(plan, body)))
  items.push({ name: 'watertight', want: 'closed', got: body.watertight ? 'closed' : openWords(body.openWhy), pass: body.watertight })
  items.push(wallItem(body, nozzle))
  const curved = curvedItem(plan, body)
  if (curved) items.push(curved)
  // a display or fine model's stacked parts stand on what the plan says they stand on, their planned height showing
  const stack = stackItem(plan, body.featureHeights, scale)
  if (stack) items.push(stack)
  if (plan.printInPlace) items.push(...fitItems(plan.printInPlace, body))
  // the gaps the plan sets, held to the same limits as the gaps measured; a plan whose pieces print together without
  // naming them (printsTogether) gets this item alone, as it names no pieces to measure
  const gapLimits = limits ?? body.fit?.limits
  if ((plan.printInPlace || together) && gapLimits) {
    const gaps = plannedGaps(plan, gapLimits)
    const under = gaps.filter((g) => !g.pass)
    if (gaps.length) items.push({ name: 'planned gaps', want: `every gap the plan sets ${gapLimitsText(gapLimits)}`, got: under.length ? under.map((g) => g.text).join('; ') : gaps.map((g) => g.text).join(', '), pass: !under.length })
  }
  // parts a hair apart, under the gap a printer keeps open: neither one piece nor apart
  if (body.loose) items.push(looseItem(body.loose))
  // a hook with a lip ends in a tip that rises, so what hangs on it does not slide off the end
  if (hasHookLip(plan) && body.hookTipRiseMm !== undefined) {
    const rise = body.hookTipRiseMm
    items.push({
      name: 'hook lip',
      want: `the hook's tip rises at least ${mm(LIP_RISE_MM)} above the hook's lowest point toward its end`,
      got: rise === null ? 'no hook reaches out past the stem' : `rises ${mm(Math.max(0, rise))}`,
      pass: rise !== null && rise >= LIP_RISE_MM,
    })
  }
  // a part that holds something keeps its floor: the cavity does not run out through the bottom
  const floor = plannedFloor(plan)
  if (floor && body.floor) items.push(floorItem(floor, body.floor))

  // a display or fine model's small parts in the filament of what they sit on vanish: a note, never a failed item, and
  // only once color is in play (colorInPlay): a build nobody asked color of is one default filament, and says nothing
  const filament = (plan.detail === 'display' || plan.detail === 'fine') && body.partBoxes && colorInPlay(body.partBoxes) ? sameFilament(body.partBoxes) : []
  // a display or fine plan's flat body with every level built square, where the plan has its ends rounded: a note too
  const notes = [...filament, ...squareEndsNotes(plan, body.outlines)]
  // what the reply passes on to the person: the same notes in their words, with no setting names
  const suggest = [...filament, ...squareEndsNotes(plan, body.outlines, SQUARE_ENDS_SUGGEST)]
  return { pass: items.every((i) => i.pass), items, ...(notes.length ? { notes, suggest } : {}) }
}

/** Loose parts: no two bodies above 0 and under the gap a printer keeps open, which neither fuse nor print apart. */
export function looseItem(l: NonNullable<BodyFacts['loose']>): CheckItem {
  const want = `every part touching the part it stands on, or at least ${mm(l.keepMm)} from it`
  if (!l.gaps.length) return { name: 'loose parts', want, got: `none among ${l.bodies} bodies`, pass: true }
  const more = l.gaps.length - NAMED_GAPS
  return { name: 'loose parts', want, got: `${l.gaps.slice(0, NAMED_GAPS).join('; ')}${more > 0 ? `; and ${more} more` : ''}: move each onto the other, or at least ${mm(l.keepMm)} away`, pass: false }
}

/**
 * A display or fine plan's curved bodies, from the loft steps tagged with them: none is one outline stretched one way
 * along its length (sectionsProblem). Null when the plan holds no level or names no curved body built
 * by a loft (a revolve or a sweep is round or follows its path by its nature).
 */
function curvedItem(plan: PartPlan, body: BodyFacts): CheckItem | null {
  if ((plan.detail !== 'display' && plan.detail !== 'fine') || !plan.curved?.length || !body.lofts?.length) return null
  const names = new Map(plan.curved.map((n) => [n.trim().toLowerCase(), n]))
  const lofts = body.lofts.filter((l) => l.feature && names.has(l.feature.toLowerCase()))
  if (!lofts.length) return null
  const problems = lofts.flatMap((l) => {
    const p = sectionsProblem(l.feature!, l)
    return p ? [p] : []
  })
  return {
    name: 'curved bodies',
    want: 'no curved body is one outline stretched one way: its sections change top and bottom along its length as well as width, as the real thing does',
    got: problems.length ? problems.join('; ') : `${lofts.length === 1 ? 'its loft is' : `all ${lofts.length} lofts are`} shaped along the length`,
    pass: !problems.length,
  }
}

/** Where a failed minimum wall is, in the words the check gives it: the part (when it is named, partNamed) and a point in the wall. */
export const WALL_WHERE = (part: string | undefined, at: readonly number[]): string => `The thinnest wall is ${part ? `in ${part}, ` : ''}near (${at.map(r2).join(', ')}) mm.`
/** How to fix a failed minimum wall, for the wall thickness the nozzle needs. */
export const WALL_FIX = (wall: string): string => `Make it at least ${wall} thick there. A lip, rim, post or arm needs that thickness too, and a cut must stop at least ${wall} short of the far side.`
/**
 * The most thin places a failed minimum wall lists, the thinnest included. The most measured so far is 12, the parts
 * under the floor in the scripted ship's final design, so a design like it is listed whole; at about 20 tokens a place,
 * 12 keep the item near 250 tokens. Past it, the rest are given by their count.
 */
export const WALL_PLACES_MAX = 12
// The sentences a failed minimum wall adds when other parts are under the floor too: the list
// after the thinnest, and the fix that takes them all in the one fix round.
/** One more thin place, as the list gives it: its part (when it is named, partNamed), its reading and a point in it. */
export const WALL_ALSO_PLACE = (part: string | undefined, got: string, at: readonly number[]): string => `${part ? `${part}, ` : ''}${got} near (${at.map(r2).join(', ')}) mm`
/** The other thin places after the thinnest (WALL_WHERE), with how many more there are past the list. */
export const WALL_ALSO = (wall: string, places: readonly string[], more: number): string => `Also under ${wall}: ${places.join('; ')}${more ? `; and ${more} more` : ''}.`
/** How to fix a failed minimum wall with several thin places: all of them in the one fix round. */
export const WALL_FIX_ALL = (wall: string): string => `Make every place listed at least ${wall} thick, all in this one fix round. A lip, rim, post or arm needs that thickness too, and a cut must stop at least ${wall} short of the far side.`

/**
 * The minimum wall: the thinnest wall away from sharp edges and points against twice the nozzle. Thinner readings
 * within two nozzle widths of a sharp outward edge or a point are the edge's taper, which the slicer drops or prints as
 * a thin line, so they warn with where they are and never fail the part; a real thin wall elsewhere still fails.
 */
function wallItem(body: BodyFacts, nozzle: number): CheckItem {
  const wall = minWallFor(nozzle)
  const want = `at least ${mm(wall)} (twice the ${mm(nozzle)} nozzle)`
  const tip = body.minWallTip
  const tipWarning = tip
    ? `${mm(tip.mm)} within ${mm(wall)} of a sharp edge or point near (${tip.at.map(r2).join(', ')}), left out of the minimum wall: the slicer prints that taper thin or drops it. Thicken it only when that edge has to be strong`
    : undefined
  if (body.minWallMm === null) {
    const unmeasured = body.minWallWhy ? `not measured (${body.minWallWhy})` : 'not measured'
    if (tip) return { name: 'minimum wall', want, got: `${mm(tip.mm)} at a sharp edge or point only`, pass: true, warning: tipWarning }
    return { name: 'minimum wall', want, got: unmeasured, pass: false }
  }
  const pass = body.minWallMm >= wall - 1e-6
  // a failed wall says where it is and how to fix it, beside the reading (got stays the reading alone)
  // with other parts under the floor too, it lists them after the thinnest, so one fix round takes them all
  const others = !pass ? (body.minWallOthers ?? []) : []
  const listed = others.slice(0, WALL_PLACES_MAX - 1).map((o) => WALL_ALSO_PLACE(o.part, mm(o.mm), o.at))
  const also = listed.length ? ` ${WALL_ALSO(mm(wall), listed, others.length - listed.length)}` : ''
  const fix = listed.length ? WALL_FIX_ALL(mm(wall)) : WALL_FIX(mm(wall))
  const place = !pass && body.minWallAt ? { where: `${WALL_WHERE(body.minWallAt.part, body.minWallAt.at)}${also}`, fix } : !pass ? { fix } : {}
  return { name: 'minimum wall', want, got: mm(body.minWallMm), pass, ...(pass && tipWarning ? { warning: tipWarning } : {}), ...place }
}

/**
 * Why a body is not closed, in words that say what to do: surfaces that touch without joining leave edges where more
 * than two faces meet (repair leaves those as they are), while gaps leave open edges and faces turned the wrong way,
 * which repair can close. When both kinds are there, each gets its own advice.
 */
function openWords(why: string | undefined): string {
  if (!why) return 'open'
  if (!/more than two faces/.test(why)) return `open: ${why}; repair the part or rebuild the step that left it open`
  const closable = [/open edge/.test(why) ? 'open edges' : null, /turned opposite ways/.test(why) ? 'edges between faces turned opposite ways' : null].filter((x): x is string => x !== null)
  if (closable.length === 0) return `open: ${why} (surfaces that touch without joining, which repair leaves as they are); rebuild that join so the shapes overlap a little`
  return `open: ${why}; repair can close the ${closable.join(' and the ')}, but it leaves surfaces that touch without joining as they are, so rebuild that join so the shapes overlap a little`
}

/** A gap as a reply writes it: 0.0, 0.2, 0.25 mm. */
export const gapMm = (v: number): string => {
  const c = Math.round(v * 100)
  return `${(c / 100).toFixed(c % 10 === 0 ? 1 : 2)} mm`
}
const listAnd = (names: readonly string[]): string => (names.length < 2 ? (names[0] ?? '') : `${names.slice(0, -1).join(', ')} and ${names.at(-1)}`)
const at = (p: V3): string => `(${p.map((c) => Math.round(c * 10) / 10).join(', ')})`
/** Tight gaps a reply names one by one; the rest are counted. */
const NAMED_GAPS = 3

/** A touch or tight gap in plain words: "Lid and Tray touch on the top face of Tray, 0.0 mm; <needs> 0.6 mm or more". */
export function gapSentence(fit: FitFacts, g: FitGap, needs: string): string {
  const name = (b: number): string => fit.bodies[b]?.name ?? `body ${b + 1}`
  // the limit fitFacts held this gap to, for its direction
  const need = g.limitMm
  const where = g.where ? ` ${g.where}` : g.kind === 'fused' ? '' : ` ${g.direction === 'z' ? 'above and below' : 'side by side'} at ${at(g.from)}`
  const what = g.kind === 'fused' ? `touch${where}, ${gapMm(0)}` : `are ${gapMm(g.gapMm)} apart${where}`
  return `${name(g.bodies[0])} and ${name(g.bodies[1])} ${what}; ${needs} ${mm(need)} or more`
}

/** A size key's words: print_gap, printGap and print-gap all read print, gap. */
export const keyWords = (key: string): string[] => key.replace(/([a-z0-9])([A-Z])/g, '$1 $2').toLowerCase().split(/[^a-z0-9]+/).filter(Boolean)

/**
 * The words that say which way a gap runs (a gap named neither way is on every face), and those that make a size with
 * gap or clearance in its name no gap: a screw's clearance hole, a bore, a count. The long way words also count inside
 * a word run together, such as verticalgap.
 */
const UP_WORDS: ReadonlySet<string> = new Set(['vertical', 'z', 'above', 'below', 'top', 'bottom', 'under', 'over', 'cap'])
const SIDE_WORDS: ReadonlySet<string> = new Set(['side', 'sides', 'xy', 'horizontal', 'radial', 'lateral'])
const NOT_GAP_WORDS: ReadonlySet<string> = new Set(['hole', 'holes', 'diameter', 'dia', 'bore', 'count'])

/**
 * Which way a planned size named as a gap runs, by its name: xy side by side, z above or below, both when the name
 * says neither (such a gap is on every face where pieces meet, so print_gap and joint_gap are held to the larger gap),
 * or null for a size that is no gap. A size is a gap when its key has gap or clearance in it (print_gap, jointGap,
 * hinge_clearance), unless a word of it says it is a hole, bore or count (hole_clearance is a screw's hole). The
 * sheet's gap rows' keys read as they mean: clearance side by side, clearance_vertical above or below.
 */
export function gapWay(key: string): 'xy' | 'z' | 'both' | null {
  const flat = key.trim().toLowerCase()
  const words = keyWords(key)
  if (!/gap|clearance/.test(flat) || words.some((w) => NOT_GAP_WORDS.has(w))) return null
  if (words.some((w) => UP_WORDS.has(w)) || /vertical|above|below/.test(flat)) return 'z'
  if (words.some((w) => SIDE_WORDS.has(w)) || /horizontal|radial|lateral/.test(flat) || flat === 'clearance') return 'xy'
  return 'both'
}

/** The line the card puts first among the assumptions of a plan whose pieces print together without printInPlace. */
export const PRINTS_TOGETHER = 'These pieces print together, so their gaps follow the fit rule'

/** The words that name pieces, and those that count them. */
const PIECE_WORDS: ReadonlySet<string> = new Set(['segment', 'segments', 'link', 'links', 'piece', 'pieces', 'part', 'parts', 'body', 'bodies', 'planet', 'planets', 'gear', 'gears'])
const COUNT_WORDS: ReadonlySet<string> = new Set(['count', 'number', 'num'])

/**
 * How many pieces a planned size counts: its value, a whole number of 2 or more, when its key names pieces and counts
 * them (segment_count, number_of_links, planet_count) or names them in the plural as its last word (tail_segments,
 * links); else 0. A count of anything else on one piece (count, fin_count, slot_count, teeth) counts no pieces.
 */
export function pieceCount(key: string, value: number): number {
  if (!Number.isInteger(value) || value < 2) return 0
  const words = keyWords(key)
  if (!words.some((w) => PIECE_WORDS.has(w))) return 0
  const last = words[words.length - 1]!
  return words.some((w) => COUNT_WORDS.has(w)) || (PIECE_WORDS.has(last) && last.endsWith('s')) ? value : 0
}

/** Printing the pieces separately, as a plan says it: printed separately, print them separately, printed as separate pieces. */
const SEPARATELY = /\b(?:print|prints|printed|printing)\s+(them\s+)?(?:separately|as\s+separate\s+(?:pieces|parts|bodies))\b/g
/** Words before it that make it the pieces': they, each, all, the pieces. */
const MANY_WORDS: ReadonlySet<string> = new Set([...[...PIECE_WORDS].filter((w) => w.endsWith('s')), 'they', 'them', 'all', 'each', 'every', 'both'])
/** Words just before it that make it no statement: not printed separately, could be printed separately. */
export const HEDGE_WORDS: ReadonlySet<string> = new Set(['not', 'never', 'no', 'without', 'cannot', 'can', 'could', 'may', 'might', 'or', 'if', 'whether', 'instead'])

/**
 * True when a plan's text says its pieces print separately: "The links are printed separately", "Each segment is
 * printed separately", "Print them separately", "All pieces print as separate pieces". Read in its own clause: one of
 * they, them, each, all, every, both or a plural piece word (links, segments) comes before it, and none of not, never,
 * no, without, can, could, may, might, or, if, whether or a word ending in n't is among the three words just before
 * it. So "the end cap is printed separately", "the links are not printed separately", "could be printed separately"
 * and "each segment is a separate piece" say nothing of the kind.
 */
export function saysSeparately(text: string): boolean {
  const t = text.toLowerCase()
  for (const m of t.matchAll(SEPARATELY)) {
    const before = (t.slice(0, m.index).split(/[.;:,!?()]/).pop() ?? '').split(/\s+/).filter(Boolean)
    if (before.slice(-3).some((w) => HEDGE_WORDS.has(w) || /n['\u2019]t$/.test(w))) continue
    if (m[1] || before.some((w) => MANY_WORDS.has(w))) return true
  }
  return false
}

/**
 * Whether a plan's pieces print together though printInPlace does not name them, read from the plan's fields: two or
 * more pieces, counted by a size (pieceCount), and a size that is a gap (gapWay). A plan with printInPlace false, or
 * whose part name or an assumption says the pieces print separately (saysSeparately), is not; its questions are not
 * read, since a question says nothing yet. A plan whose printInPlace names its pieces prints in place anyway.
 */
export function printsTogether(plan: Pick<PartPlan, 'part' | 'features' | 'assumptions' | 'printInPlace'>): boolean {
  if (plan.printInPlace !== undefined) return false
  const sizes = plan.features.flatMap((f) => Object.entries(f.sizes))
  if (!sizes.some(([k, v]) => pieceCount(k, v) >= 2) || !sizes.some(([k]) => gapWay(k))) return false
  return ![plan.part, ...plan.assumptions].some(saysSeparately)
}

/** The limits in words: "at least 0.3 mm side by side and 0.4 mm above or below (PLA, 0.4 mm nozzle, 0.2 mm layers)". */
export const gapLimitsText = (l: FitLimits): string => `at least ${mm(l.sideMm)} side by side and ${mm(l.verticalMm)} above or below (${l.material.toUpperCase()}, ${mm(l.nozzleMm)} nozzle, ${mm(l.layerHeightMm)} layers)`

/**
 * Each size a plan names as a gap, held to the fit rule's limit for its way (the larger for a gap on every face), in
 * words: "print_gap of Spinner: gap 0.3 mm (vertical) is under the 0.4 mm this printer needs between moving parts; use
 * 0.4 mm", or "clearance 0.3 mm (side)" when it clears. Inch sizes are held in mm.
 */
export function plannedGaps(plan: PartPlan, limits: FitLimits): { pass: boolean; text: string }[] {
  const scale = plan.units === 'in' ? MM_PER_IN : 1
  const out: { pass: boolean; text: string }[] = []
  for (const f of plan.features) {
    for (const [key, v] of Object.entries(f.sizes)) {
      const way = gapWay(key)
      if (!way) continue
      const z = way === 'z' || (way === 'both' && limits.verticalMm >= limits.sideMm)
      const need = z ? limits.verticalMm : limits.sideMm
      const got = v * scale
      const dir = z ? 'vertical' : 'side'
      const pass = got >= need - 1e-6
      out.push({ pass, text: pass ? `${key} ${gapMm(got)} (${dir})` : `${key} of ${f.name}: gap ${gapMm(got)} (${dir}) is under the ${mm(need)} this printer needs between moving parts; use ${mm(need)}` })
    }
  }
  return out
}

/** Pieces items that failed only on how a part holding several pieces is named (fitItems): a miss that is not the part's fault. */
const NAMING_MISS = new WeakSet<CheckItem>()

/** Whether a failed item failed only on a part's name, which a model can fix by naming it, not by changing the part. */
export const isNamingMiss = (item: CheckItem): boolean => NAMING_MISS.has(item)

/**
 * The print-in-place items: pieces (as many separate bodies as the plan names, none fused or merged into another)
 * and gaps (every gap between moving pieces at least the fit rule's limit, and every piece near another).
 */
export function fitItems(pieces: readonly string[], body: BodyFacts): CheckItem[] {
  const want = `${pieces.length} separate pieces (${pieces.join(', ')})`
  const fit = body.fit
  if (!fit) {
    // the engine's or the link's own words stay in body.fitWhy, for logs; the item says it plainly
    const got = 'not measured (the gap check could not run)'
    return [
      { name: 'pieces', want, got, pass: false },
      { name: 'gaps', want: 'the gaps between moving pieces measured', got, pass: false },
    ]
  }
  const { limits } = fit
  const name = (b: number): string => fit.bodies[b]?.name ?? `body ${b + 1}`
  const pair = (g: FitGap): string => `${name(g.bodies[0])} and ${name(g.bodies[1])}`
  const fused = fit.gaps.filter((g) => g.kind === 'fused')

  // pieces: the plan's count, each a body of its own, by the plan's names
  const { missing, free, answered, copied, answeredBy } = unmatched(pieces, fit.bodies)
  // bodies of one part (a mirrored leaf, an arrayed link) go by their part's name with a number, and no tool names a
  // body on its own: with the count right, names left over are read as such bodies, one each, when every body left over
  // is one and its part answers no other name (else a piece merged into another would pass as a mirrored body)
  const bodiesIn = new Map<number, number>()
  for (const b of fit.bodies) bodiesIn.set(b.part, (bodiesIn.get(b.part) ?? 0) + 1)
  const shared = missing.length > 0 && free.length === missing.length && free.every((b) => (bodiesIn.get(fit.bodies[b]!.part) ?? 0) > 1 && !answered.has(fit.bodies[b]!.part))
  const named = fit.pieces === pieces.length && (!missing.length || shared)
  // the same bodies with their part answering a name too: a mirrored leaf whose part is named for one leaf, or a piece
  // merged into another beside a mirrored part. The names cannot tell them apart, so it fails, saying how to name it
  const standIn = fit.pieces === pieces.length && !shared && missing.length > 0 && free.length === missing.length && free.every((b) => (bodiesIn.get(fit.bodies[b]!.part) ?? 0) > 1 && answered.has(fit.bodies[b]!.part))
  // every body left over a part of its own, as many as the names left over, with the count right: only the names are
  // off, which the model fixes by naming the parts, not by rebuilding them
  const renameOnly = fit.pieces === pieces.length && !shared && !standIn && missing.length > 0 && free.length === missing.length && free.every((b) => bodiesIn.get(fit.bodies[b]!.part) === 1)
  let got: string
  // names an array copy answers by its place in the row, said so, as the bodies of one part are
  const sources = [...new Set(copied.map(([, b]) => fit.bodies[b]!.array!.of))]
  const byCopy = copied.length ? `${listAnd(copied.map(([p]) => p))} ${copied.length === 1 ? 'is' : 'are'} ${listAnd(copied.map(([, b]) => name(b)))}, in the array of ${listAnd(sources)}` : ''
  if (fit.pieces === pieces.length && shared) {
    const of = new Set(free.map((b) => fit.bodies[b]!.part)).size === 1 ? 'bodies of one part' : 'bodies of parts that hold several'
    got = `${fit.pieces} pieces (${byCopy ? `${byCopy}; ` : ''}${listAnd(missing)} ${missing.length === 1 ? 'is' : 'are'} ${listAnd(free.map(name))}, ${of})`
  } else if (standIn) {
    const parts = [...new Set(free.map((b) => fit.bodies[b]!.part))]
    const whose = parts.map((k) => `${fit.bodies.find((b) => b.part === k)!.partName ?? `part ${k + 1}`} (${listAnd(answeredBy.get(k) ?? [])})`)
    got = `${fit.pieces} pieces, but ${listAnd(missing)} ${missing.length === 1 ? 'is' : 'are'} not among them: ${listAnd(free.map(name))} ${free.length === 1 ? 'is another body' : 'are other bodies'} of ${listAnd(whose)}, which already ${parts.length === 1 ? 'answers' : 'answer'} a piece's name. Bodies of one part take the plan's names only when the part's own name is none of them: build that part under a name that is no piece's and check again, or make each piece a part of its own`
  } else if (renameOnly) {
    const pairs = renames(missing, free.map(name))
    const off = pairs.map(([p, b]) => `${b} is not named ${p}`)
    const rest = free.map(name).filter((b) => !pairs.some(([, x]) => x === b))
    if (rest.length) off.push(`${pairs.length ? 'the other pieces left over are' : rest.length === 1 ? 'the piece left over is' : 'the pieces left over are'} ${listAnd(rest)}`)
    const one = missing.length === 1
    got = `${fit.pieces} pieces, but ${listAnd(missing)} ${one ? 'is' : 'are'} not among them: ${off.join('; ')}. ${one ? 'It is a piece' : 'Each is a piece'} of its own, so only the ${one ? 'name is' : 'names are'} off: give ${one ? 'the part its plan name' : rest.length ? "each part one of the plan's names" : 'each part its plan name'} and check again, without changing its shape`
  } else if (fit.pieces === pieces.length && missing.length) got = `${fit.pieces} pieces, but ${listAnd(missing)} ${missing.length === 1 ? 'is' : 'are'} not among them (the bodies are ${listAnd(fit.bodies.map((b) => b.name))}); name each piece as the plan does`
  else if (fit.pieces === pieces.length) got = `${fit.pieces} pieces${byCopy ? ` (${byCopy})` : ''}`
  else if (fit.pieces < pieces.length) {
    const known = new Set(fit.bodies.flatMap((b) => [b.name, ...(b.array ? [copyName(b.array)] : [])]).map((n) => n.trim().toLowerCase()))
    const merged = pieces.filter((p) => !known.has(p.trim().toLowerCase()))
    const told = fused.map((g) => `${pair(g)} touch${g.where ? ` ${g.where}` : ''}, so they print as one piece; leave the planned gap between them`)
    if (merged.length && fit.pieces === 1) told.push(`${listAnd([...merged, ...pieces.filter((p) => !merged.includes(p))])} are one piece; keep them as separate bodies`)
    else if (merged.length) told.push(`${listAnd(merged)} ${merged.length === 1 ? 'is' : 'are'} not a body of its own; keep each piece as a separate body`)
    got = `${fit.pieces} ${fit.pieces === 1 ? 'piece' : 'pieces'}${told.length ? `: ${told.join('; ')}` : `; keep each piece as a separate body`}`
  } else {
    const planned = new Set(pieces.map((p) => p.trim().toLowerCase()))
    const extra = fit.bodies.filter((b) => !planned.has(b.name.trim().toLowerCase()) && !(b.array && planned.has(copyName(b.array).toLowerCase()))).map((b) => b.name)
    got = `${fit.pieces} pieces, ${fit.pieces - pieces.length} more than planned${extra.length ? ` (${listAnd(extra)})` : ''}; join each loose body to the piece it belongs to`
  }
  const items: CheckItem[] = [{ name: 'pieces', want, got, pass: named }]
  if (standIn || renameOnly) NAMING_MISS.add(items[0]!)

  // gaps: every touch and tight gap, then pieces that meet no other piece
  const gapsWant = `at least ${mm(limits.sideMm)} side by side and ${mm(limits.verticalMm)} above or below between moving pieces (${limits.material.toUpperCase()}, ${mm(limits.nozzleMm)} nozzle, ${mm(limits.layerHeightMm)} layers)`
  const tight = fit.gaps.filter((g) => g.kind !== 'apart')
  const sentence = (g: FitGap): string => gapSentence(fit, g, 'this print-in-place plan needs')
  if (tight.length) {
    const more = tight.length - NAMED_GAPS
    items.push({ name: 'gaps', want: gapsWant, got: `${tight.slice(0, NAMED_GAPS).map(sentence).join('; ')}${more > 0 ? `; and ${more} more ${more === 1 ? 'gap' : 'gaps'} under the limit` : ''}`, pass: false })
    return items
  }
  if (fit.bodies.length < 2) {
    items.push({ name: 'gaps', want: gapsWant, got: 'no gaps: the part is one piece', pass: false })
    return items
  }
  // a piece no other comes near is not part of the assembly
  const near = new Set<number>()
  for (const g of fit.gaps) for (const b of g.bodies) near.add(b)
  const alone = fit.bodies.map((_, b) => b).filter((b) => !near.has(b))
  if (alone.length) {
    // how far the closest of them is from any other piece: their boxes' gap, never more than the real one, and the
    // NEAR_MM the engine looked within, so the distance said is one they are at least
    const boxGap = (p: number, q: number): number => {
      const [a, c] = [fit.bodies[p]?.box, fit.bodies[q]?.box]
      if (!a || !c) return 0
      return Math.hypot(...[0, 1, 2].map((k) => Math.max(0, c.min[k]! - a.max[k]!, a.min[k]! - c.max[k]!)))
    }
    const nearest = Math.min(...alone.map((p) => Math.min(...fit.bodies.map((_, q) => (q === p ? Infinity : boxGap(p, q))))))
    items.push({ name: 'gaps', want: gapsWant, got: lonePieces(alone.map(name), Math.floor(Math.max(nearest, NEAR_MM))), pass: false })
    return items
  }
  const least = fit.gaps.reduce((a, g) => (g.gapMm < a.gapMm ? g : a))
  items.push({ name: 'gaps', want: gapsWant, got: `smallest gap ${gapMm(least.gapMm)}, between ${pair(least)}`, pass: true })
  return items
}

/**
 * Pieces of a print-in-place part that join no other piece, and how far the closest of them is from the nearest other
 * piece, in whole mm (at least that far). The sentence for them has one form for one piece, one for two, one for more.
 */
export function lonePieces(names: readonly string[], mm: number): string {
  const fix = 'Pieces that print in place print at their joints, each its planned gap from the piece it joins'
  if (names.length === 1) return `${names[0]} joins no other piece: it is ${mm} mm or more from the nearest. ${fix}, so move it there before checking again.`
  const who = names.length === 2 ? `${names[0]} and ${names[1]}` : `${names[0]}, ${names[1]} and ${names.length - 2} more`
  return `${who} join no other piece: each is ${mm} mm or more from the nearest. ${fix}, so move each one there before checking again.`
}

/**
 * Which body left over each missing plan name most likely is, for saying what to rename: a body whose name starts with
 * the plan name as whole words (Segment 1 head for Segment 1) when only one does, then the last name with the last body.
 * Matching stays exact; this only words the miss.
 */
function renames(missing: readonly string[], left: readonly string[]): [string, string][] {
  const key = (v: string): string => v.trim().toLowerCase()
  const out: [string, string][] = []
  const names = [...missing]
  const bodies = [...left]
  for (const p of missing) {
    const starts = bodies.filter((b) => key(b).startsWith(`${key(p)} `))
    if (starts.length !== 1 || missing.filter((q) => key(starts[0]!).startsWith(`${key(q)} `)).length !== 1) continue
    out.push([p, starts[0]!])
    names.splice(names.indexOf(p), 1)
    bodies.splice(bodies.indexOf(starts[0]!), 1)
  }
  if (names.length === 1 && bodies.length === 1) out.push([names[0]!, bodies[0]!])
  return missing.flatMap((p) => out.filter(([q]) => q === p))
}

/**
 * The name an array copy answers by its place in the row: the part copied ends in a number (Segment 1, Planet 1), so
 * its copy n is that number plus n - 1 (Segment 2, Planet 3); else the part's name and n (Foot 1 for the part itself,
 * Foot 2 for the copy geom.array named so).
 */
export function copyName(a: { of: string; n: number }): string {
  const m = /^(.*\S)\s+(\d+)$/.exec(a.of.trim())
  return m ? `${m[1]} ${Number(m[2]) + a.n - 1}` : `${a.of.trim()} ${a.n}`
}

/**
 * The plan's piece names no body answers to, one body per name: a body's own name ("Pin 2", "Pin (part 3)") first, then
 * its part's name, then the name its place in an array gives it (copyName), without regard to case; the bodies no name
 * took; the parts whose bodies took a name; and the names taken by place in an array, with their bodies.
 */
function unmatched(pieces: readonly string[], bodies: FitFacts['bodies']): { missing: string[]; free: number[]; answered: Set<number>; copied: [string, number][]; answeredBy: Map<number, string[]> } {
  const key = (v: string): string => v.trim().toLowerCase()
  const free = new Set(bodies.map((_, b) => b))
  const answered = new Set<number>()
  const answeredBy = new Map<number, string[]>()
  const take = (p: string, of: (b: FitFacts['bodies'][number]) => string | undefined): number | undefined => {
    const b = [...free].find((k) => of(bodies[k]!) !== undefined && key(of(bodies[k]!)!) === key(p))
    if (b === undefined) return undefined
    free.delete(b)
    answered.add(bodies[b]!.part)
    answeredBy.set(bodies[b]!.part, [...(answeredBy.get(bodies[b]!.part) ?? []), p])
    return b
  }
  const left = pieces.filter((p) => take(p, (b) => b.name) === undefined).filter((p) => take(p, (b) => b.partName) === undefined)
  const copied: [string, number][] = []
  const missing = left.filter((p) => {
    const b = take(p, (x) => (x.array ? copyName(x.array) : undefined))
    if (b !== undefined) copied.push([p, b])
    return b === undefined
  })
  return { missing, free: [...free], answered, copied, answeredBy }
}

/** Diameters as the card writes them: "4 x 3.4 mm" for repeats, sizes apart by commas, largest count first. */
function holeSizes(diameters: number[]): string {
  const counts = new Map<number, number>()
  for (const d of diameters) counts.set(r2(d), (counts.get(r2(d)) ?? 0) + 1)
  return [...counts.entries()]
    .sort((a, b) => b[1] - a[1] || a[0] - b[0])
    .map(([d, n]) => (n === 1 ? mm(d) : `${n} x ${mm(d)}`))
    .join(', ')
}

type PlannedHole = NonNullable<PartPlan['holes']>[number]

/**
 * Each recess row against the blind openings read on the part: as many as its count whose width (a round one's
 * diameter, a slit's width across) is within HOLE_MM of the planned diameter, closest first, each opening once. A row
 * with fewer fails, saying what was read. `widths` are the round openings taken, each of which may also read as a hole.
 */
function recessItems(rows: readonly PlannedHole[], found: BodyFacts['recesses'], scale: number): { items: CheckItem[]; widths: number[] } {
  const items: CheckItem[] = []
  const widths: number[] = []
  const used = new Set<number>()
  const all = found ?? []
  for (const row of rows) {
    const want = row.diameter * scale
    const count = row.count ?? 1
    const near = all
      .map((r, j) => ({ r, j, off: Math.abs(r.widthMm - want) }))
      .filter((x) => !used.has(x.j) && x.off <= HOLE_MM)
      .sort((a, b) => a.off - b.off || a.j - b.j)
      .slice(0, count)
    for (const x of near) {
      used.add(x.j)
      // only a round one also reads as a hole in a flat face
      if (x.r.round) widths.push(x.r.widthMm)
    }
    const words = (rs: readonly NonNullable<BodyFacts['recesses']>[number][]): string => {
      // a rim read on a curved side is off by hundredths from one opening to the next: name them to a tenth
      const tenth = (v: number): string => `${Math.round(v * 10) / 10} mm`
      const by = new Map<string, number>()
      for (const r of rs) {
        const k = r.round ? `${tenth(r.widthMm)} round` : `${tenth(r.widthMm)} by ${tenth(r.lengthMm)} slit`
        by.set(k, (by.get(k) ?? 0) + 1)
      }
      return [...by].map(([k, n]) => (n === 1 ? k : `${n} x ${k}`)).join(', ')
    }
    const others = all.filter((_, j) => !used.has(j))
    const got = near.length
      ? `${words(near.map((x) => x.r))}${near.length < count ? ` (${count - near.length} short)` : ''}`
      : found === undefined
        ? 'not read'
        : others.length
          ? `none at that size; read ${words(others)}`
          : 'no recess'
    items.push({ name: row.name, want: `${count === 1 ? '' : `${count} x `}${mm(want)} recess`, got, pass: near.length === count })
  }
  return { items, widths }
}
type FoundHole = BodyFacts['holes'][number]

/**
 * Each planned row with the body's holes that stand for it (up to its count), closest diameters first, so one wrong
 * hole does not shift the others. A body hole no row took goes to the row it fits within 0.1 mm as a surplus (the
 * closest such row), else to the extras.
 */
function matchHoles(planned: PlannedHole[], found: FoundHole[], scale: number): { rows: { hole: PlannedHole; found: FoundHole[]; surplus: FoundHole[] }[]; extra: FoundHole[] } {
  const taken = planned.map(() => [] as number[])
  const used = new Set<number>()
  const pairs: [number, number, number][] = []
  planned.forEach((h, k) => found.forEach((f, j) => pairs.push([Math.abs(f.diameterMm - h.diameter * scale), k, j])))
  pairs.sort((a, b) => a[0] - b[0] || a[1] - b[1] || a[2] - b[2])
  for (const [, k, j] of pairs) {
    if (used.has(j) || taken[k]!.length >= (planned[k]!.count ?? 1)) continue
    taken[k]!.push(j)
    used.add(j)
  }
  const surplus = planned.map(() => [] as FoundHole[])
  const extra: FoundHole[] = []
  found.forEach((f, j) => {
    if (used.has(j)) return
    let best = -1
    planned.forEach((h, k) => {
      const off = Math.abs(f.diameterMm - h.diameter * scale)
      if (off <= HOLE_MM && (best < 0 || off < Math.abs(f.diameterMm - planned[best]!.diameter * scale))) best = k
    })
    if (best >= 0) surplus[best]!.push(f)
    else extra.push(f)
  })
  return { rows: planned.map((hole, k) => ({ hole, found: taken[k]!.sort((a, b) => a - b).map((j) => found[j]!), surplus: surplus[k]! })), extra }
}

/**
 * Who made a plan: the mimir tab's plan card ('card', the person's plan) or an integrator over design.put_plan
 * ('client'). A client can never replace or push out a card plan.
 */
export type PlanOrigin = 'card' | 'client'

/** A plan, who made it, and the design it was built in, when that is known. */
export interface PlanEntry {
  plan: PartPlan
  origin: PlanOrigin
  design?: string
  /** How many design.check runs against this plan failed; absent for none. */
  failedChecks?: number
  /** Its last check failed and its part has not been rebuilt as a new design since: the next check may follow one. */
  replaceable?: true
  /** The designs open when its last check failed: a rebuild to fix that check is a design none of these. */
  openAtFail?: string[]
  /** A check failed only on how a part was named, once, without using the fix round (waiveNaming). */
  namingWaived?: true

  /** The check that used up the fix round, once it has; later checks of the plan return it without measuring again. */
  closed?: { summary: string; output: Record<string, unknown> }

  /**
   * The person changed sizes on a sheet after the plan was approved and before its part was built, so the plan no
   * longer says what to build: design.check refuses it and it ties to no design, until a new design.plan is answered.
   */
  stale?: true

  /**
   * A stale plan after a later design.plan was answered, approved or declined: its part no longer waits for it, and
   * design.check refuses it for good, since the person confirmed other sizes than it holds. It ties to no design.
   */
  superseded?: true

  /**
   * The design the mimir tab's chat started for the plan's part, which its build waits on while the plan is stale. Kept
   * apart from `design` (a stale plan ties to none), and design.check does not read it.
   */
  claimed?: string

  /** Its last design.check passed; a whole new design of its part is then refused (design.new). */
  passed?: true
  /** A check of it has passed at least once: its part was built, and a later failed check comes from a change since. */
  passedOnce?: true
  /** The person asked for a change to the built part (an asked amend): a check that change breaks is fixed or undone. */
  followUp?: true
  /** Failed checks since its last pass, once it has passed; a follow-up change that breaks it is fixed or undone. */
  failsSincePass?: number
  /**
   * The items its last measured check failed, by name (empty when it passed); absent before its first check. The
   * project file keeps it with the plan, so it holds after a reopen too.
   */
  failing?: string[]
  /**
   * The items that were failing when the person's change began (asked, reopenAfterBuild): its last measured check's, or
   * the check that used its fix round when no other is known. A check after the change that fails only on these was
   * not broken by it. Emptied by a pass.
   */
  failingBefore?: string[]

  /** How many times the build changed the plan with an amend (plan-amend.ts), plus one: absent for the plan as first approved. */
  revision?: number
  /** The failed check count when it was last amended: one amend per fix round. */
  amendedAt?: number
  /** Why it was last amended, as the build said it. */
  amendWhy?: string
}

/**
 * The fit check (geom.fit_check) last run on a design: the design as it was then (designStamp) and the parts it
 * measured, every part or these. A print-in-place plan is checked only after one on the design as built.
 */
export interface FitCheckRun {
  stamp: string
  parts: 'all' | readonly number[]
}

/** design.check's answer for a stale plan a later plan's answer superseded (PlanEntry.superseded), naming no id or tool. */
export const supersededPlanNote = (part: string): string =>
  `Nothing was checked. The person changed sizes after the plan for ${part} was approved, and a newer plan has been answered since, so this plan no longer says what to build and is not checked. Check the part against the newer plan, or if the person turned it down, make a new plan with the confirmed sizes first.`

/**
 * design.check's answer for a plan whose sizes changed after it was approved (PlanEntry.stale), naming no id. On the
 * card's side (`card`, the mimir card's step row) it names no tool or plan field either.
 */
export const stalePlanNote = (part: string, card = false): string =>
  `Nothing was checked. The person changed sizes after the plan for ${part} was approved, so the part is not checked against it. ${card ? 'Make the plan again with the confirmed sizes and the same moving pieces' : 'Call design.plan again with the confirmed sizes and the same printInPlace'}, build from that plan and check against it.`

/**
 * Fix rounds a plan gets after a failed design.check: one. The check after it that fails too is the last; it says to
 * stop building and tell the person what is off.
 */
export const FIX_ROUNDS = 1

/**
 * Whether a plan's one fix round is open: a check of it failed, the check that ends the round has not come (closed),
 * and its part has not passed before nor been changed as the person asked since (a check such a change breaks is fixed
 * or undone instead, changeBroke).
 */
export const fixRoundIsOpen = (entry: Pick<PlanEntry, 'failedChecks' | 'closed' | 'passed' | 'passedOnce' | 'followUp'>): boolean =>
  !entry.closed && !entry.passed && !entry.passedOnce && !entry.followUp && (entry.failedChecks ?? 0) >= 1 && (entry.failedChecks ?? 0) <= FIX_ROUNDS

/**
 * What a failed check says while its plan's fix round is open: that this check is not the last, what to change and to
 * check again, so a reply does not stop on the first miss. It names no tool, as the mimir card's step row shows it too.
 */
export const fixRoundOpen = (planId: string): string =>
  `This is not the last check: the plan has one fix round, and it is open. Fix each failed item now (change the part until it has what the plan wants, or, for a planned size the build cannot keep, change the plan with amends), then check plan ${planId} again. Do not stop or ask the person yet; only a second failed check ends the building.`

/**
 * What a failed check says once its part has passed before: a change made since broke it, so it is fixed or undone in
 * the same turn, never left as a question that holds up what the person asks next. The second failure in a row since
 * the pass asks for the undo. It names no tool, as the mimir card's step row shows it too.
 */
export const changeBroke = (planId: string, fails: number): string =>
  fails >= 2
    ? `The part was built to plan ${planId} before this change, and it still fails after a fix: undo the change that broke it now, check plan ${planId} again, and say in the reply what you undid and why it could not stay. Do not ask the person how to go on, and make whatever else they asked for.`
    : `The part was built to plan ${planId} before this change, so the change broke it. Fix that change now, in this turn (smaller, shallower or fewer, until the failed item passes), then check plan ${planId} again; or undo it and say why it could not stay. Do not stop or ask the person how to go on, and make whatever else they asked for.`

/** Plans kept at most for each origin; putting one more drops the one of that origin put longest ago. */
export const MAX_PLANS = 50

/** Where plans wait for design.check, by planId. The plan card and design.put_plan put them here; tests and scripts may too. */
export interface PlanRegistry {
  /**
   * Keeps a plan (checked against the schema), replacing one with the same planId; `design` ties it to a design.
   * `origin` defaults to 'client'. A client plan whose planId belongs to a card plan is refused (throws).
   */
  put(plan: PartPlan, design?: string, origin?: PlanOrigin): void
  /**
   * Ties a kept plan to the design it was built in, for a plan made before the design; false when there is no such
   * plan, or it is stale (its part waits for a new plan) or superseded.
   */
  tie(planId: string, design: string): boolean
  /**
   * Ties a plan whose last check failed to the new design its part was rebuilt in, once: the next replacement waits for
   * another failed check. False when there is no such plan or it has no replacement left.
   */
  replace(planId: string, design: string): boolean
  /** The planIds of the kept plans tied to a design. */
  tiedTo(design: string): string[]
  /**
   * Counts a design.check of a kept plan; returns how many of its checks have failed (0 when there is no such plan). A
   * failed check lets the part be rebuilt as a new design once (replace), started after it: `open` is the designs open
   * then, which a rebuild is none of. A pass ends that. `failed` is the items it failed, by name, kept as the plan's
   * failing; a failed check of a follow-up that fails only on items already failing before the change
   * (failingBefore) is not counted as one the change broke (failsSincePass).
   */
  checked(planId: string, pass: boolean, open?: readonly string[], failed?: readonly string[]): number
  /**
   * A check that failed only on how a part holding several pieces is named: the first one per plan leaves the fix round
   * alone and lets the part be rebuilt as a new design started after it (as a failed check does), and returns true.
   * False when there is no such plan or it had its one.
   */
  waiveNaming(planId: string, open: readonly string[]): boolean
  /** Keeps the check that used up a plan's fix round, for every later check of it to return. */
  close(planId: string, last: { summary: string; output: Record<string, unknown> }): void
  /** Marks a kept plan stale: sizes changed after it was approved. False when there is no such plan. */
  stale(planId: string): boolean
  /**
   * Turns a stale plan's mark into superseded, once a new plan for its part was answered (approved or declined): design.check
   * keeps refusing it. A plan that is not stale is left as it is.
   */
  supersede(planId: string): void
  /**
   * Counts an amend of a kept plan (plan-amend.ts), put already with its new sizes: its revision goes up by one, and no
   * other amend is taken before another check fails. Returns the new revision, or 0 for an unknown plan.
   */
  amended(planId: string, why: string): number
  /**
   * Counts a change the person asked for (design.plan with amends and asked), put already: its revision goes up by one,
   * and the fix round starts again, since the build that follows is a new one. Returns the new revision, or 0.
   */
  asked(planId: string, words: string): number
  /** A closed plan whose part changed since: open again as a change after the build (followUp), its fix round cleared. */
  reopenAfterBuild(planId: string): void
  /** Records the design the chat started for a kept plan's part, stale or not (PlanEntry.claimed); no-op for an unknown plan. */
  claim(planId: string, design: string): void
  /** Keeps the fit check just run on a design, replacing the one before. */
  fitChecked(design: string, run: FitCheckRun): void
  /** The fit check last run on a design, or undefined. */
  fitCheckOf(design: string): FitCheckRun | undefined
  get(planId: string): PlanEntry | undefined
  /** The plan put last (of `origin` alone, when given), or undefined when there is none. */
  latest(origin?: PlanOrigin): PartPlan | undefined
  /** Forgets every plan. */
  clear(): void
}

/** Thrown when a client plan would replace a card plan. */
export class PlanOwnedError extends Error {
  constructor(readonly planId: string) {
    super(`planId: ${planId} is a plan the person made in the mimir tab; give your plan its own planId`)
    this.name = 'PlanOwnedError'
  }
}

/**
 * The items a plan fails as far as its checks know, by name: its last measured check's, else those of the check that
 * used its fix round (kept in the project file as it was returned), else none known (an empty list: nothing failed
 * before, so any failure after a change is the change's).
 */
function failingNow(entry: PlanEntry): string[] {
  if (entry.failing) return [...entry.failing]
  const items = (entry.closed?.output as { items?: unknown } | undefined)?.items
  return Array.isArray(items) ? items.flatMap((x) => (x && typeof x === 'object' && (x as { pass?: unknown }).pass === false && typeof (x as { name?: unknown }).name === 'string' ? [(x as { name: string }).name] : [])) : []
}

/** Whether a failed check of a follow-up fails only on items that were failing before the person's change. */
export function failedBefore(entry: Pick<PlanEntry, 'failingBefore'>, failed: readonly string[] | undefined): boolean {
  const before = entry.failingBefore
  return !!before && !!failed && failed.length > 0 && failed.every((n) => before.includes(n))
}

/** A registry of up to MAX_PLANS card plans and MAX_PLANS client plans, the oldest of each put dropped first. */
export function createPlanRegistry(): PlanRegistry {
  const plans = new Map<string, PlanEntry>()
  const fits = new Map<string, FitCheckRun>()
  return {
    put(plan, design, origin = 'client') {
      const p = tidyPlan(partPlanSchema.parse(plan))
      if (origin === 'client' && plans.get(p.planId)?.origin === 'card') throw new PlanOwnedError(p.planId)
      // the same planId put again is the same plan: its failed checks, and a used fix round, carry over
      const was = plans.get(p.planId)
      const counts = { ...(was?.failedChecks ? { failedChecks: was.failedChecks } : {}), ...(was?.replaceable ? { replaceable: was.replaceable } : {}), ...(was?.openAtFail ? { openAtFail: was.openAtFail } : {}), ...(was?.namingWaived ? { namingWaived: was.namingWaived } : {}), ...(was?.closed ? { closed: was.closed } : {}), ...(was?.passedOnce ? { passedOnce: was.passedOnce } : {}), ...(was?.followUp ? { followUp: was.followUp } : {}), ...(was?.failsSincePass ? { failsSincePass: was.failsSincePass } : {}), ...(was?.failing ? { failing: [...was.failing] } : {}), ...(was?.failingBefore ? { failingBefore: [...was.failingBefore] } : {}), ...(was?.stale ? { stale: was.stale } : {}), ...(was?.superseded ? { superseded: was.superseded } : {}), ...(was?.claimed ? { claimed: was.claimed } : {}), ...(was?.revision ? { revision: was.revision } : {}), ...(was?.amendedAt !== undefined ? { amendedAt: was.amendedAt } : {}), ...(was?.amendWhy ? { amendWhy: was.amendWhy } : {}) }
      plans.delete(p.planId)
      plans.set(p.planId, design ? { plan: p, origin, design, ...counts } : { plan: p, origin, ...counts })
      const mine = [...plans.entries()].filter(([, e]) => e.origin === origin)
      for (let k = 0; k < mine.length - MAX_PLANS; k++) plans.delete(mine[k]![0])
    },
    tie(planId, design) {
      const entry = plans.get(planId)
      if (!entry || entry.stale || entry.superseded) return false
      entry.design = design
      return true
    },
    replace(planId, design) {
      const entry = plans.get(planId)
      if (!entry?.replaceable) return false
      entry.design = design
      delete entry.replaceable
      delete entry.openAtFail
      return true
    },
    tiedTo: (design) => [...plans.values()].filter((e) => e.design === design).map((e) => e.plan.planId),
    checked(planId, pass, open, failed) {
      const entry = plans.get(planId)
      if (!entry) return 0
      if (pass) {
        delete entry.replaceable
        delete entry.openAtFail
        entry.passed = true
        entry.passedOnce = true
        entry.failsSincePass = 0
        entry.failing = []
        if (entry.failingBefore) entry.failingBefore = []
      } else {
        delete entry.passed
        if (failed) entry.failing = [...failed]
        if ((entry.passedOnce || entry.followUp) && !failedBefore(entry, failed)) entry.failsSincePass = (entry.failsSincePass ?? 0) + 1
        entry.failedChecks = (entry.failedChecks ?? 0) + 1
        entry.replaceable = true
        if (open) entry.openAtFail = [...open]
        else delete entry.openAtFail
      }
      return entry.failedChecks ?? 0
    },
    waiveNaming(planId, open) {
      const entry = plans.get(planId)
      if (!entry || entry.namingWaived) return false
      entry.namingWaived = true
      entry.replaceable = true
      entry.openAtFail = [...open]
      return true
    },
    close(planId, last) {
      const entry = plans.get(planId)
      if (entry) entry.closed = last
    },
    stale(planId) {
      const entry = plans.get(planId)
      if (!entry) return false
      entry.stale = true
      return true
    },
    supersede(planId) {
      const entry = plans.get(planId)
      if (!entry?.stale) return
      delete entry.stale
      entry.superseded = true
    },
    amended(planId, why) {
      const entry = plans.get(planId)
      if (!entry) return 0
      entry.revision = (entry.revision ?? 1) + 1
      entry.amendedAt = entry.failedChecks ?? 0
      entry.amendWhy = why
      return entry.revision
    },
    asked(planId, words) {
      const entry = plans.get(planId)
      if (!entry) return 0
      entry.revision = (entry.revision ?? 1) + 1
      // what fails before the change is the change's to leave alone: a check after it is held to the rest
      entry.failingBefore = failingNow(entry)
      // a change the person asked for once the part is built: a check it breaks is fixed or undone, never a stop
      entry.followUp = true
      entry.failsSincePass = 0
      delete entry.closed
      delete entry.amendedAt
      delete entry.failedChecks
      entry.amendWhy = `asked: ${words}`
      return entry.revision
    },
    reopenAfterBuild(planId) {
      const entry = plans.get(planId)
      if (!entry) return
      entry.failingBefore = failingNow(entry)
      delete entry.closed
      entry.followUp = true
      entry.failsSincePass = 0
    },
    claim(planId, design) {
      const entry = plans.get(planId)
      if (entry) entry.claimed = design
    },
    fitChecked: (design, run) => void fits.set(design, { stamp: run.stamp, parts: run.parts === 'all' ? 'all' : [...run.parts] }),
    fitCheckOf: (design) => fits.get(design),
    get: (planId) => plans.get(planId),
    latest: (origin) => [...plans.values()].filter((e) => !origin || e.origin === origin).at(-1)?.plan,
    clear: () => {
      plans.clear()
      fits.clear()
    },
  }
}
