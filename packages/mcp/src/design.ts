// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Designs: a part a client models step by step, kept as the same CAD history a person's edits make
// (@slicerx/cad-history, docs/cad-history.md). Each modeling tool given a `design` adds one step and replays it
// on the engine, so a saved design opens in SlicerX with every step editable. A new step that fails is dropped
// and its reason returned: a design never keeps a broken edit the client did not ask for.
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { HISTORY_VERSION, IDENTITY, appendStep, bakeMesh, designNamed, engineWords, exactOps, noDesignMessage, parseHistories, replayHistory, stepId, unstopped, type AddOptions, type DesignHost, type EngineCall, type History, type HistoryMesh, type Mat4, type PaintTexts, type SolidLimits, type Step, type StepParams, type StepStatus } from '@slicerx/cad-history'
import { soup, slug, type Design, type DesignFiles } from './design-tools'
import { writeBinaryStl, readStlPositions } from './mesh'
import { resolveModel, ToolInputError, type PathPolicy } from './models'
import { readZip, writeZip } from './zip'
import { BodyRevisions } from '@slicerx/cad-history/body-revisions'
import { productName } from '@slicerx/contracts'
import { entryData, projectFiles } from '@slicerx/threemf'

export { designArg, designSummary, designTools, faceAt, item, partAt, type Design, type DesignFiles } from './design-tools'

export interface DesignDeps {
  engine: EngineCall
  policy: PathPolicy
  /** Whether the engine holds bodies between calls (a served engine, geom-served.ts), so replays keep them there. */
  keepsBodies?: () => Promise<boolean>
  /** How many times the engine's process has stopped on its own (geom-served.ts, DesignEngine.stops). */
  stops?: () => number
}

/**
 * Why `engine` cannot make exact solids, or null when it can. It asks the engine for its body count (brep.count),
 * which an sx-geom with the exact kernel answers and one without refuses ("brep.count is not in this build"). This is
 * the one place that asks; a report of which kernel the engine has replaces it here.
 */
export async function exactKernel(engine: EngineCall): Promise<string | null> {
  let count: { bodies?: number } | undefined
  try {
    count = (await engine('brep.count', {})) as { bodies?: number }
  } catch (e) {
    return `This sx-geom has no exact kernel: ${(e as Error).message}`
  }
  return count && Number.isInteger(count.bodies) && count.bodies! >= 0 ? null : 'The exact kernel did not return its body count.'
}

/** Keeps the designs of this server, and runs their steps: the MCP server's design host. */
export class Designs implements DesignHost {
  private readonly all = new Map<string, Design>()
  private seq = 0
  private readonly revisions = new BodyRevisions()

  constructor(readonly deps: DesignDeps) {}

  revision(id: string): string {
    return this.revisions.current(this.get(id).id)
  }

  call(op: string, request: unknown): Promise<unknown> {
    return this.deps.engine(op, request)
  }

  get(id: string): Design {
    const d = this.all.get(id)
    if (d) return d
    // a design given by its name where its id goes: the one design of that name, else the ids there are
    const named = designNamed(this.list(), id)
    if (named) return named
    throw new ToolInputError(noDesignMessage(id, this.list(), { start: 'slicerx_design_new', list: 'slicerx_design_list' }), 'not_found')
  }

  list(): Design[] {
    return [...this.all.values()]
  }

  async create(name: string, base: HistoryMesh[], history?: History, transform: Mat4 = [...IDENTITY], options?: { exact?: boolean }): Promise<Design> {
    const exact = history?.exact || options?.exact
    if (exact) {
      await this.exactOpen()
      if ((history?.base ?? base).length) throw new ToolInputError('Exact designs start from native features. Imported meshes cannot be converted by this option.')
      const kernel = await exactKernel(this.deps.engine)
      if (kernel) throw new ToolInputError(kernel)
    }
    const id = `d${++this.seq}`
    const source = history ?? { version: HISTORY_VERSION, base, steps: [] }
    const d: Design = { id, name, history: exact ? { ...source, exact: true } : source, transform, parts: base, status: [], madeBy: {}, written: 0, redo: [] }
    if (d.history.steps.length) await this.replay(d)
    else { this.export(d); this.revisions.register(id) }
    this.all.set(id, d)
    return d
  }

  async solidLimits(): Promise<SolidLimits | undefined> {
    // a body held by number never goes between calls as text
    if (await this.deps.keepsBodies?.()) return undefined
    const { maxSolidText, maxSolid } = await exactOps(this.deps.engine)
    return { textChars: maxSolidText, ...maxSolid }
  }

  /** Adds a step on part `part` (-1 for every part) and keeps it only when it goes through. */
  async add(d: Design, part: number, params: StepParams, label?: string, opts?: AddOptions): Promise<Step> {
    return (await this.addStep(d, part, params, label, opts, false)).step
  }

  async addWithReceipt(d: Design, part: number, params: StepParams, label?: string, opts?: AddOptions) {
    return this.addStep(d, part, params, label, opts, true)
  }

  private async addStep(d: Design, part: number, params: StepParams, label: string | undefined, opts: AddOptions | undefined, receipt: boolean) {
    const guard = () => { if (opts?.expectedRevision !== undefined) this.revisions.assert(d.id, opts.expectedRevision) }
    guard()
    const step: Step = { id: stepId(), part, transform: [...d.transform], params, ...(label ? { label } : {}), ...(opts?.sketch ? { sketch: opts.sketch } : {}), ...(opts?.feature ? { feature: opts.feature } : {}), ...(opts?.group ? { group: opts.group } : {}) }
    const history = appendStep(d.history, step)
    const r = await this.run(history)
    const st = r.status[r.status.length - 1]
    if (st?.state !== 'done') throw new ToolInputError(`The step did not go through: ${unstopped(engineWords(st?.message ?? 'the steps before it are broken'))}. The design is unchanged.`, 'invalid_input', { design: d.id })
    guard()
    // a fillet or chamfer that left edges out keeps which, so a later replay that leaves out others says so
    const made = st.skipped && (params.op === 'edge.fillet' || params.op === 'edge.chamfer') && params.skipped === undefined ? appendStep(d.history, { ...step, params: { ...params, skipped: st.skipped.map((x) => x.index) } }) : history
    this.keep(d, made, r)
    d.redo = []
    const committed = receipt ? structuredClone(d) : d
    return { step: committed.history.steps[committed.history.steps.length - 1]!, revision: this.revision(d.id), design: committed }
  }

  async trial(d: Design, part: number, params: StepParams): Promise<HistoryMesh[]> {
    const r = await this.run(appendStep(d.history, { id: stepId(), part, transform: [...d.transform], params }))
    const st = r.status[r.status.length - 1]
    if (st?.state !== 'done') throw new ToolInputError(`The step would not go through: ${unstopped(st?.message ?? 'the steps before it are broken')}.`, 'invalid_input', { design: d.id })
    return r.parts
  }

  /** Replays the design as it is, after an edit of its steps. */
  async replay(d: Design, opts?: { expectedRevision?: string }): Promise<void> {
    const guard = () => { if (opts?.expectedRevision !== undefined) this.revisions.assert(d.id, opts.expectedRevision) }
    guard()
    const r = await this.run(d.history)
    guard()
    this.keep(d, d.history, r)
  }

  /**
   * Refuses unless this server may make exact designs: on a served engine, which holds bodies by number, with
   * SLICERX_EXACT=1 or the developer opt-in SX_BREP_DEV=1; on one process per call only with SX_BREP_DEV=1, since that
   * route sends each body back as solid text, which sx-geom takes only with SX_BREP_DEV=1 (packages/geom/src/json.rs).
   * Whether the engine has the exact kernel is exactKernel's, asked when a design is made.
   */
  private async exactOpen(): Promise<void> {
    if (process.env['SX_BREP_DEV'] === '1') return
    if (!(await this.deps.keepsBodies?.())) throw new ToolInputError('This sx-geom runs once per call, with no serve mode, so exact designs here need the developer opt-in SX_BREP_DEV=1.')
    if (process.env['SLICERX_EXACT'] !== '1') throw new ToolInputError('Exact designs are off: set SLICERX_EXACT=1 to turn them on, or the developer opt-in SX_BREP_DEV=1.')
  }

  /** How this server's replays run: with bodies held in the engine when it is served. */
  private async held(): Promise<{ keepsBodies?: true }> {
    return (await this.deps.keepsBodies?.()) ? { keepsBodies: true } : {}
  }

  /** A history replayed as this server's replays run, without keeping it (DesignHost.replayed). */
  async replayed(history: History): Promise<Awaited<ReturnType<typeof replayHistory>>> {
    return this.replayOnce(history, false)
  }

  /**
   * The history replayed, and once more from the start when the engine's process stopped on its own under it (a
   * crash, or ended from outside): the steps' answers do not depend on the process, and its bodies went with it. A
   * step the engine refused, or a panic it answered, is not run again.
   */
  private async replayOnce(history: History, exact: boolean): Promise<Awaited<ReturnType<typeof replayHistory>>> {
    const go = async () => replayHistory(this.deps.engine, exact ? { history, exact: true } : { history }, await this.held())
    const stops = this.deps.stops
    const before = stops?.()
    try {
      const r = await go()
      if (!stops || stops() === before || !r.status.some((s) => s.state === 'broken')) return r
    } catch (e) {
      if (!stops || stops() === before || (e as { name?: string }).name === 'AbortError') throw e
    }
    return go()
  }

  private async run(history: History): Promise<Awaited<ReturnType<typeof replayHistory>>> {
    if (history.exact) await this.exactOpen()
    const r = await this.replayOnce(history, history.exact === true)
    if (history.exact) {
      const broken = r.status.find(s => s.state === 'broken' || s.state === 'skipped')
      // a cause for a developer, when the step's sentence covers more than one (StepStatus.cause)
      if (broken || r.exactFellBack?.length) throw new ToolInputError(`Exact replay stopped: ${unstopped(broken?.message ?? 'a step requires the mesh path')}. The design is unchanged.`, 'invalid_input', broken?.cause ? { cause: broken.cause } : undefined)
    }
    return r
  }

  private keep(d: Design, history: History, r: Awaited<ReturnType<typeof replayHistory>>): void {
    // A step that broke keeps its sentence, as the app shows it.
    const next: Design = { ...d,
      history: { ...history, steps: history.steps.map((s, i) => withBroken(s, r.status[i])) },
      parts: r.parts, status: r.status, madeBy: r.madeBy ?? {},
      ...(r.meshParts ? { meshParts: r.meshParts } : {}),
    }
    this.export(next)
    Object.assign(d, next)
    if (!next.stl) delete d.stl
    if (!r.meshParts) delete d.meshParts
    this.revisions.register(d.id)
  }

  /** Writes the parts as one STL in the object's frame, so slicing and the mesh tools can take the result. */
  private export(d: Design): void {
    if (!d.parts.length) {
      delete d.stl
      return
    }
    const dir = join(this.deps.policy.outDir, 'designs', d.id)
    mkdirSync(dir, { recursive: true })
    d.written = (d.written ?? 0) + 1
    const file = join(dir, `${slug(d.name)}-${d.written}.stl`)
    writeFileSync(file, writeBinaryStl(soup(d.parts.map((p) => bakeMesh(p, d.transform)))))
    d.stl = file
  }
}

function withBroken(s: Step, st: StepStatus | undefined): Step {
  const { broken: _b, note: _n, ...rest } = s
  return { ...rest, ...(st?.state === 'broken' ? { broken: st.message ?? 'The step failed.' } : {}), ...(st?.note ? { note: st.note } : {}) }
}

/** An STL's triangles as an indexed mesh, with corners at the same place joined. */
export function stlMesh(buf: Buffer, name: string): HistoryMesh {
  const pos = readStlPositions(buf)
  const bits = new Uint32Array(pos.buffer, pos.byteOffset, pos.length)
  // 0 and minus 0 are one place, and so is any NaN
  const word = (i: number): number => (pos[i] === 0 ? 0 : Number.isNaN(pos[i]) ? 0x7fc00000 : bits[i]!)
  const same = (a: number, b: number): boolean => a === b || (Number.isNaN(a) && Number.isNaN(b))
  // point numbers plus 1 by a hash of the corner, 0 for a free place; twice the corners, so there is always one
  let size = 1024
  while (size < (pos.length / 3) * 2) size *= 2
  const table = new Int32Array(size)
  const positions: number[] = []
  const indices: number[] = []
  for (let i = 0; i + 2 < pos.length; i += 3) {
    const x = pos[i]!
    const y = pos[i + 1]!
    const z = pos[i + 2]!
    let h = Math.imul(word(i), 0x9e3779b1) ^ Math.imul(word(i + 1), 0x85ebca77) ^ Math.imul(word(i + 2), 0xc2b2ae3d)
    h = Math.imul(h ^ (h >>> 15), 0x2c1b3c6d)
    let at = (h ^ (h >>> 13)) & (size - 1)
    let v = table[at]! - 1
    while (v >= 0 && !(same(positions[v * 3]!, x) && same(positions[v * 3 + 1]!, y) && same(positions[v * 3 + 2]!, z))) {
      at = (at + 1) & (size - 1)
      v = table[at]! - 1
    }
    if (v < 0) {
      v = positions.length / 3
      table[at] = v + 1
      positions.push(x, y, z)
    }
    indices.push(v)
  }
  if (!indices.length) throw new ToolInputError(`${name}: the model has no triangles`)
  return { name, slot: 1, positions, indices }
}

/**
 * A design as a 3MF project, written by the app's own writer (@slicerx/threemf): one object on plate 1 whose parts are
 * components with their filament slots and paint (Orca and Bambu Studio's model_settings.config), and the CAD history
 * beside it as the design timeline the app saves (Metadata/slicerx_history.json), so it opens in the app as the
 * app's own files do. A design carries no print settings, so the file has none: a slicer opens it as a model and
 * places it on its bed.
 */
export function design3mf(d: Design): Buffer {
  if (!d.parts.length) throw new ToolInputError('The design has no parts yet; add a step that makes a body first.')
  const paint = Object.fromEntries(d.parts.flatMap((p, i) => (p.paint ? [[i, p.paint] as const] : [])))
  const files = projectFiles({
    plates: [{ name: '', objects: [{ id: d.id, name: d.name, parts: d.parts, paint, transform: d.transform, history: d.history }], settings: {} }],
    bed: { widthMm: 0, depthMm: 0 },
    application: productName(),
  })
  return writeZip(entryData(files))
}

/** A part as the engine's 3MF reader (sx-geom `format.read3mf`) gives it, its mesh as numbers. */
interface EnginePart {
  name?: string
  meshName?: string
  kind?: string
  kindText?: string | null
  slot?: number | null
  positions?: number[]
  indices?: number[]
  /** Painted triangles per layer as [triangle, code] pairs, or null with no paint. */
  paint?: Partial<Record<PaintLayer, [number, string][]>> | null
}

interface EngineObject {
  id: number
  name?: string
  /** The build item's transform as 3MF writes it (rows of a 4x3 matrix), in the file's unit. */
  transform?: number[]
  slot?: number | null
  parts?: EnginePart[]
}

type PaintLayer = keyof PaintTexts

/** What each kind of part that is not printed is called in Bambu Studio and Orca. */
const KIND_WORDS: Record<string, string> = { negative: 'negative part', modifier: 'modifier part', support_blocker: 'support blocker', support_enforcer: 'support enforcer' }

/** A 3MF transform (rows of a 4x3 matrix, in the file's unit) as a column-major Mat4 in millimeters. */
function fileMatrix(t: number[] | undefined, unitScale: number): Mat4 {
  if (!t || t.length !== 12 || t.some((x) => !Number.isFinite(x))) return [...IDENTITY]
  const v = (i: number): number => t[i]!
  return [v(0), v(1), v(2), 0, v(3), v(4), v(5), 0, v(6), v(7), v(8), 0, v(9) * unitScale, v(10) * unitScale, v(11) * unitScale, 1]
}

function paintOf(p: EnginePart['paint']): PaintTexts | undefined {
  if (!p) return undefined
  const out: PaintTexts = {}
  for (const [layer, pairs] of Object.entries(p) as [PaintLayer, [number, string][] | undefined][]) {
    if (pairs?.length) out[layer] = Object.fromEntries(pairs)
  }
  return Object.keys(out).length ? out : undefined
}

/**
 * The objects of a 3MF as designs to open, read by the engine's 3MF reader: those with a SlicerX CAD history keep
 * it, the others start from their printed parts (in their object's space, slots and paint kept) with no steps yet.
 * Modifiers and other volumes are left out and named.
 */
/** Color paint from a 3MF's textures for the designs it opens: the filament colors (slot 1 first) and how to map to them. */
export interface TextureOpen {
  filaments: string[]
  mode?: 'nearest' | 'palette'
}

/** What the texture painted on one opened design (sx-geom paint.texture). */
export interface TextureSummary {
  colors: number[]
  slots: { slot: number; areaMm2: number }[]
  palette?: string[]
  notes: string[]
}

interface TextureReply extends TextureSummary {
  textured: boolean
  parts: { slot: number | null; paint: Record<string, string> }[]
  palette: string[]
}

/** Paints the parts of one object from the 3MF's textures; the summary, or undefined when nothing there is textured. */
async function paintFromTexture(engine: EngineCall, base64: string, parts: HistoryMesh[], texture: TextureOpen): Promise<TextureSummary | undefined> {
  const reply = (await engine('paint.texture', { source: { threemf: { base64 } }, parts: parts.map((p) => ({ positions: p.positions, indices: p.indices })), filaments: texture.filaments, mode: texture.mode ?? 'nearest' })) as TextureReply
  if (!reply.textured) return undefined
  reply.parts.forEach((r, i) => {
    const p = parts[i]
    if (!p || r.slot === null) return
    p.slot = r.slot
    // the texture's paint takes the place of the part's color paint
    const { color: _old, ...rest } = p.paint ?? {}
    const paint = Object.keys(r.paint).length ? { ...rest, color: Object.fromEntries(Object.entries(r.paint).map(([k, v]) => [Number(k), v])) } : rest
    if (Object.keys(paint).length) p.paint = paint
    else delete p.paint
  })
  return { colors: reply.colors, slots: reply.slots, ...(reply.palette.length ? { palette: reply.palette } : {}), notes: reply.notes }
}

export async function readDesigns(engine: EngineCall, buf: Buffer, label: string, texture?: TextureOpen): Promise<OpenedDesign[]> {
  return (await readDesignFile(engine, buf, label, texture)).designs
}

/** An object of a 3MF to open as a design (readDesigns), with what its texture painted when asked. */
export type OpenedDesign = { name: string; transform: Mat4; history?: History; base: HistoryMesh[]; skipped: string[]; texture?: TextureSummary }

/**
 * The objects of a 3MF as designs to open (readDesigns), with the engine reader's notes on what it skipped or read
 * another way (a painting in a newer facets JSON version, a part type it does not know), each once.
 */
export async function readDesignFile(engine: EngineCall, buf: Buffer, label: string, texture?: TextureOpen): Promise<{ designs: OpenedDesign[]; notes: string[] }> {
  const zip = readZip(buf, label)
  // Only whether it is there: a main model can be larger than a text read takes, and the engine reads it below.
  if (!zip.names().includes('3D/3dmodel.model')) throw new ToolInputError(`${label} is not a 3MF project: it has no 3D/3dmodel.model`, 'unsupported_format')
  let read: { unitScale?: number; objects?: EngineObject[]; notes?: unknown }
  try {
    read = (await engine('format.read3mf', { data: { base64: buf.toString('base64') } })) as typeof read
  } catch (e) {
    throw new ToolInputError(`${label}: ${e instanceof Error ? e.message : String(e)}`, 'invalid_model')
  }
  const unitScale = read.unitScale ?? 1
  const objects = (read.objects ?? []).flatMap((o) => {
    const name = o.name || `Object ${o.id}`
    const parts: HistoryMesh[] = []
    const skipped: string[] = []
    for (const p of o.parts ?? []) {
      const partName = p.name || p.meshName || name
      if (p.kind && p.kind !== 'normal') {
        skipped.push(`${partName} (${KIND_WORDS[p.kind] ?? p.kind.replace(/_/g, ' ')})`)
        continue
      }
      const paint = paintOf(p.paint)
      parts.push({ name: partName, slot: p.slot ?? o.slot ?? 1, positions: p.positions ?? [], indices: p.indices ?? [], ...(paint ? { paint } : {}) })
    }
    return parts.length ? [{ id: String(o.id), name, transform: fileMatrix(o.transform, unitScale), parts, skipped }] : []
  })
  const painted = new Map<string, TextureSummary>()
  if (texture) {
    const base64 = buf.toString('base64')
    for (const o of objects) {
      const t = await paintFromTexture(engine, base64, o.parts, texture)
      if (t) painted.set(o.id, t)
    }
  }
  const files = new Map<string, Uint8Array>()
  for (const n of zip.names()) if (n.startsWith('Metadata/slicerx_history')) files.set(n, zip.read(n) ?? new Uint8Array())
  const histories = parseHistories(files, new Set(objects.map((o) => o.id)))
  const designs = objects.map((o) => {
    const h = histories.get(o.id)
    const t = painted.get(o.id)
    return { name: o.name, transform: o.transform, ...(h ? { history: h } : {}), base: o.parts, skipped: o.skipped, ...(t ? { texture: t } : {}) }
  })
  const notes = [...new Set((Array.isArray(read.notes) ? read.notes : []).filter((n): n is string => typeof n === 'string' && n.trim() !== '').map((n) => n.trim()))]
  return { designs, notes }
}

/** A name as a file name: letters and digits of any script, with a hyphen for what a path may not hold. */
const fileStem = (s: string): string => [...s.normalize('NFC').replace(/[^\p{L}\p{M}\p{N}_.-]+/gu, '-').replace(/^-+|-+$/g, '')].slice(0, 60).join('') || 'design'

/** The server's files for the design tools: models from paths, URLs and samples, 3MF files in the output folder. */
export function designFiles(policy: PathPolicy, engine: EngineCall): DesignFiles {
  return {
    async model(from, name) {
      return [stlMesh(readFileSync(await resolveModel(policy, from)), name)]
    },
    async open(path, texture) {
      return readDesignFile(engine, readFileSync(await resolveModel(policy, path)), path, texture)
    },
    async save(d, fileName) {
      const dir = join(policy.outDir, 'designs')
      mkdirSync(dir, { recursive: true })
      const base = fileStem((fileName ?? d.name).replace(/\.3mf$/i, ''))
      const path = join(dir, `${base}.3mf`)
      const bytes = design3mf(d)
      writeFileSync(path, bytes)
      return { path, bytes: bytes.length }
    },
  }
}
