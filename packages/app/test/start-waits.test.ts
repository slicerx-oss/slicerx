// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A slice heats the bed and the nozzle and waits for both before anything is extruded, on every route a slice takes:
// the app's open and the config it slices a plate with, and the MCP server's slicerx_slice_file, with and without
// project_gcode "profile". The Prusa MK3.5 is checked on each: a project with no G-code of its own, a project with its
// own start, and a plain model. Runs where sx (cargo build -p sx-cli --release) is built.
import { execFileSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { basename, dirname, join, resolve } from 'node:path'
import { afterAll, describe, expect, it } from 'vitest'
import type { Host, MeshHandle } from '@slicerx/contracts'
import { createContext, serverTools } from '@slicerx/mcp'
import { listPrinterProfiles, printerConfig } from '@slicerx/settings'
import { boxStl } from '../../mcp/test/helpers'
import { scriptKeyProject } from '../../mcp/test/script-key-project'
import { binBuilt, SX_BUILD } from './binaries'

const { openModelBytes } = await import('../src/state/actions')
const { profileReady, startProfileSync } = await import('../src/state/profile-sync')
const { startProjectPrinterSync } = await import('../src/project/project-printer')
const { get, set } = await import('../src/state/store')
const { plateSliceConfig } = await import('../src/state/slice-plate')
const { activeMeta } = await import('../src/plate/plates')
const { unzipEntries } = await import('../src/export/unzip')
const { zip } = await import('../src/export/zip')

const sxBin = process.env['SLICERX_TEST_SX_BIN'] ?? resolve(__dirname, '../../../target/release/sx')
const dir = mkdtempSync(join(tmpdir(), 'start-waits-'))
afterAll(() => rmSync(dir, { recursive: true, force: true }))

const MK35 = { id: 'my-mk35', vendor: 'Prusa Research', model: 'MK3.5' }
const MK35_PROJECT = { printer_settings_id: 'Prusa MK3.5 0.4 nozzle', printer_model: 'MK3.5', gcode_flavor: 'marlin2' }
/** A start of the project's own that heats, homes and waits, as a person might have written it. */
const OWN_START = '; own start\nM140 S[bed_temperature_initial_layer_single]\nM104 S[nozzle_temperature_initial_layer]\nG28\nM190 S[bed_temperature_initial_layer_single]\nM109 S[nozzle_temperature_initial_layer]\nG1 Z5 F3000\n'

const handle = (id: string): MeshHandle => ({ id, hash: id, name: id, triangles: 12, bboxMm: [20, 20, 20], openEdges: 0, parts: [] })
const host = { kind: 'web', capabilities: { threads: 1 }, slicer: { loadParts: async (name: string, parts: { name: string; slot?: number }[]) => ({ ...handle(name), parts: parts.map((p) => ({ name: p.name, slot: p.slot ?? 1, triangles: 12 })) }) } } as unknown as Host
const buf = (b: Uint8Array): ArrayBuffer => b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength) as ArrayBuffer

async function settled(): Promise<void> {
  for (let i = 0; i < 4; i++) {
    await new Promise((r) => setTimeout(r, 30))
    await profileReady()
  }
}

/** A one-cube project saved for `printer`, with no G-code of its own, or with `start` as its start G-code. */
async function project(name: string, printer: Record<string, string>, start?: string): Promise<string> {
  const entries = await unzipEntries(scriptKeyProject())
  const files = [...entries].map(([n, data]) => {
    if (n !== 'Metadata/project_settings.config') return { name: n, data: Uint8Array.from(data) }
    const s = JSON.parse(new TextDecoder().decode(data)) as Record<string, unknown>
    const kept = Object.fromEntries(Object.entries(s).filter(([k]) => k !== 'hold_probe_temp' && !k.endsWith('_gcode')))
    return { name: n, data: JSON.stringify({ ...kept, ...printer, ...(start ? { machine_start_gcode: start } : {}) }) }
  })
  const path = join(dir, name)
  writeFileSync(path, zip(files))
  return path
}

/** The config the app slices with on `printer`: after opening `file` on a fresh plate, or with nothing opened. */
async function appConfig(printer: { id: string; vendor: string; model: string }, file?: string): Promise<Record<string, unknown>> {
  set((s) => ({ plate: [], plates: [{ ...s.plates[0]!, id: 'plate-1', name: 'Plate 1', objects: [], settings: {} }], activePlate: 'plate-1', projectSettings: null, projectPrinter: null, projectOpenAsk: null, fileSlotColors: [], printerId: printer.id, printerModel: printer, printerNozzles: {}, nozzleReported: {}, easyTouched: [], goal: 'standard', goalBase: 'standard', overrides: {}, vouchedGcode: {}, toast: null }))
  startProfileSync()
  startProjectPrinterSync()
  await settled()
  if (file) {
    await openModelBytes(host, basename(file), buf(readFileSync(file)), undefined, { fresh: true })
    await settled()
  }
  const s = get()
  return plateSliceConfig(s, activeMeta(s)) as unknown as Record<string, unknown>
}

type SliceFile = { input: { parse: (a: unknown) => unknown }; run: (a: unknown, c: unknown) => Promise<{ structured: Record<string, unknown> }> }

/** slicerx_slice_file in the MCP server: its G-code, and the request it sent sx. */
async function mcpSlice(file: string, profiles: string[], out: string, extra: Record<string, unknown> = {}): Promise<{ gcode: string; request: Record<string, unknown> }> {
  const ctx = await createContext({ engine: 'sx', sxBin, allowDirs: [dirname(file)], outDir: out, printers: 'off' })
  const tool = serverTools(ctx).find((t) => t.name.endsWith('slice_file')) as unknown as SliceFile
  const r = await tool.run(tool.input.parse({ model: file, profiles, ...(file.endsWith('.3mf') ? { plate: 1, project_settings: true } : {}), ...extra }), { progress: () => {} })
  const path = r.structured['gcode_path'] as string
  return { gcode: readFileSync(path, 'utf8'), request: JSON.parse(readFileSync(join(dirname(path), 'request.json'), 'utf8')) as Record<string, unknown> }
}

/** The same request with the app's config in place of the server's, sliced by sx. */
function appSlice(request: Record<string, unknown>, config: Record<string, unknown>, out: string): string {
  mkdirSync(out, { recursive: true })
  const path = join(out, 'app-request.json')
  writeFileSync(path, JSON.stringify({ ...request, config }))
  execFileSync(sxBin, ['slice', '--request', path, '--out-dir', out], { stdio: 'pipe' })
  return readFileSync(join(out, 'slice.gcode'), 'utf8')
}

/**
 * The heat commands that run before the first move that extrudes: the bed's and the nozzle's, set (M140, M104) and
 * waited for (M190, M109), each with the temperature it names.
 */
function heatBeforeFirstExtrusion(gcode: string): string[] {
  const out: string[] = []
  for (const raw of gcode.split('\n')) {
    const line = raw.split(';')[0]!.trim()
    const e = /^G[01]\b.*\bE(-?[\d.]+)/.exec(line)
    if (e && Number(e[1]) > 0) break
    if (/^M(104|109|140|190)\b/.test(line)) out.push(line)
  }
  return out
}

/** Whether the bed and the nozzle are both waited for, at a temperature above zero, before the first extrusion. */
function waitsForHeat(gcode: string): { bed: boolean; nozzle: boolean } {
  const heat = heatBeforeFirstExtrusion(gcode)
  const waits = (code: string) => heat.some((l) => l.startsWith(code) && /\b[SR](\d+)/.test(l) && Number(/\b[SR](\d+)/.exec(l)![1]) > 0)
  return { bed: waits('M190'), nozzle: waits('M109') }
}

describe.skipIf(!binBuilt(sxBin, SX_BUILD))('a slice waits for the bed and the nozzle before it prints', () => {
  it('on the Prusa MK3.5, for a project with no G-code of its own, in the app and the MCP server', { timeout: 120_000 }, async () => {
    const file = await project('mk35-no-gcode.3mf', MK35_PROJECT)
    const mcp = await mcpSlice(file, ['machine:prusa-mk3.5'], join(dir, 'bare-mcp'))
    expect(waitsForHeat(mcp.gcode)).toEqual({ bed: true, nozzle: true })
    const app = appSlice(mcp.request, await appConfig(MK35, file), join(dir, 'bare-app'))
    expect(waitsForHeat(app)).toEqual({ bed: true, nozzle: true })
  })

  it('on the Prusa MK3.5, for a project with its own start, in the app and with project_gcode "profile"', { timeout: 120_000 }, async () => {
    const file = await project('mk35-own-start.3mf', MK35_PROJECT, OWN_START)
    // "profile" puts the printer's own start in place of the project's: the maker's, which waits too.
    const mcp = await mcpSlice(file, ['machine:prusa-mk3.5'], join(dir, 'own-mcp'), { project_gcode: 'profile' })
    expect(waitsForHeat(mcp.gcode)).toEqual({ bed: true, nozzle: true })
    expect(mcp.gcode).toContain('M862.3 P "MK3.5"')
    const app = appSlice(mcp.request, await appConfig(MK35, file), join(dir, 'own-app'))
    expect(waitsForHeat(app)).toEqual({ bed: true, nozzle: true })
  })

  it('on the Prusa MK3.5, for a plain model, in the app and the MCP server', { timeout: 120_000 }, async () => {
    const file = join(dir, 'cube20.stl')
    writeFileSync(file, boxStl(20, 20, 20))
    const mcp = await mcpSlice(file, ['machine:prusa-mk3.5'], join(dir, 'stl-mcp'))
    expect(waitsForHeat(mcp.gcode)).toEqual({ bed: true, nozzle: true })
    const app = appSlice(mcp.request, await appConfig(MK35), join(dir, 'stl-app'))
    expect(waitsForHeat(app)).toEqual({ bed: true, nozzle: true })
  })

  // A printer with no G-code family has no start text, and the engine writes its own: set the bed and the nozzle,
  // home, then wait for the bed and the nozzle, the start a plain model gets with no printer profile.
  it('on a printer SlicerX has no G-code for, in the app, the MCP server and with project_gcode "profile"', { timeout: 120_000 }, async () => {
    const unknown = { printer_settings_id: 'Workshop bench printer 0.4 nozzle', printer_model: 'Workshop bench printer', gcode_flavor: 'marlin2' }
    const bare = await mcpSlice(await project('unknown-no-gcode.3mf', unknown), [], join(dir, 'unknown-bare'))
    expect(waitsForHeat(bare.gcode)).toEqual({ bed: true, nozzle: true })
    // The project's own start waits; "profile" must not put a start that does not in its place.
    const own = await mcpSlice(await project('unknown-own-start.3mf', unknown, OWN_START), [], join(dir, 'unknown-own'), { project_gcode: 'profile' })
    expect(waitsForHeat(own.gcode)).toEqual({ bed: true, nozzle: true })
    expect(heatBeforeFirstExtrusion(own.gcode).map((l) => l.split(' ')[0])).toEqual(['M140', 'M104', 'M190', 'M109'])
    expect(own.gcode).toMatch(/\nM140 S\d+\nM104 S\d+\nG28\nM190 S\d+\nM109 S\d+\n/)
    const app = appSlice(bare.request, await appConfig({ id: 'my-bench', vendor: 'Workshop', model: 'Bench printer' }), join(dir, 'unknown-app'))
    expect(waitsForHeat(app)).toEqual({ bed: true, nozzle: true })
  })
})

/**
 * How the start of a sliced file gets the bed and the nozzle hot before the first layer: it waits for both itself
 * (M190 and M109), or it hands both temperatures to the printer's own start macro, which heats and waits on the
 * printer (Klipper's START_PRINT and PRINT_START, Anycubic's G9111), where the file cannot show the wait. Anything else
 * starts printing on a bed or a nozzle that may still be cold.
 */
function startHeat(gcode: string): 'waits' | 'macro' | 'none' {
  const lines = gcode.split('\n')
  const start = lines.slice(0, lines.findIndex((l) => l.startsWith(';LAYER_CHANGE'))).map((l) => l.split(';')[0]!.trim())
  const waits = (code: string) => start.some((l) => new RegExp(`^${code}\\b.*\\b[SRD]\\d`).test(l))
  if (waits('M190') && waits('M109')) return 'waits'
  const macro = start.some((l) => /^[A-Z][A-Z0-9_]*\b/.test(l) && !/^[GMT]\d/.test(l) && /\b(BED|BED_TEMP)=[1-9]/i.test(l) && /\b(EXTRUDER|EXTRUDER_TEMP|HOTEND)=[1-9]/i.test(l))
  const anycubic = start.some((l) => /^G9111\b/.test(l) && /\bbedTemp=[1-9]/.test(l) && /\bextruderTemp=[1-9]/.test(l))
  return macro || anycubic ? 'macro' : 'none'
}

// Their maker starts pass the bed and nozzle temperatures to START_PRINT (Creality), PRINT_START (Qidi) or G9111
// (Anycubic), and the printer's own macro heats and waits.
const MACRO_STARTS = ['anycubic-kobra-x', 'creality-ender-3-v3', 'creality-ender-3-v3-plus', 'creality-hi', 'creality-k1', 'creality-k1-max', 'creality-k1-se', 'creality-k1c', 'creality-k2-plus', 'qidi-q1-pro', 'qidi-q2', 'qidi-x-plus-4']

describe.skipIf(!binBuilt(sxBin, SX_BUILD))('every catalog printer heats before the first layer', () => {
  it('waits for the bed and the nozzle, or hands both temperatures to the printer\'s own start macro', { timeout: 280_000 }, async () => {
    const file = join(dir, 'cube10.stl')
    writeFileSync(file, boxStl(10, 10, 10))
    const heat: Record<string, string> = {}
    for (const p of listPrinterProfiles()) {
      // The server's request places the cube on this printer's bed; the app's config replaces the server's.
      const mcp = await mcpSlice(file, [`machine:${p.id}`], join(dir, 'all', p.id, 'mcp'))
      const config = await appConfig({ id: `my-${p.id}`, vendor: p.vendor, model: p.model })
      // The app slices on this printer: its bed and its firmware.
      const own = printerConfig(p.id) as unknown as Record<string, unknown>
      for (const k of ['printable_area', 'printable_height', 'gcode_flavor']) expect(config[k], `${p.id} ${k}`).toEqual(own[k])
      heat[p.id] = startHeat(appSlice(mcp.request, config, join(dir, 'all', p.id, 'app')))
    }
    expect(Object.entries(heat).filter(([, h]) => h === 'none').map(([id]) => id)).toEqual([])
    // The printers whose maker start leaves the heating to the printer's start macro, named so a new one is seen.
    expect(Object.entries(heat).filter(([, h]) => h === 'macro').map(([id]) => id).sort()).toEqual(MACRO_STARTS)
  })
})
