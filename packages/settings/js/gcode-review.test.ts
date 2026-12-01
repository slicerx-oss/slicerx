// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
import { createHash } from 'node:crypto'
import { describe, expect, it } from 'vitest'
import { gcodeFingerprint, isStockGcode, normalizeGcode, reviewProjectGcode } from './gcode-review'
import { printerConfig } from './profiles'
import { sha256Hex } from './sha256'

const a1 = printerConfig('bambu-a1') as unknown as Record<string, string>
const start = a1['machine_start_gcode']!
const end = a1['machine_end_gcode']!

describe('SHA-256', () => {
  it('matches the standard test vectors', () => {
    expect(sha256Hex('')).toBe('e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855')
    expect(sha256Hex('abc')).toBe('ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad')
    expect(sha256Hex('a'.repeat(1000))).toBe('41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3')
    expect(sha256Hex('abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq')).toBe('248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1')
    for (const t of ['déjà vu', start]) expect(sha256Hex(t)).toBe(createHash('sha256').update(t).digest('hex'))
  })
})

describe('stock G-code', () => {
  it('is the Bambu Lab A1 start G-code as SlicerX ships it, with M211, M500 and M18 in it', () => {
    expect(start).toMatch(/^M211 X0 Y0 Z0/m)
    expect(start).toMatch(/^\s*M500/m)
    expect(start).toMatch(/^M18/m)
    expect(isStockGcode('bambu-a1', 'machine_start_gcode', start)).toBe(true)
    // Line endings, trailing spaces and blank lines do not count.
    const crlf = start.split('\n').map((l) => `${l}  `).join('\r\n\r\n')
    expect(normalizeGcode(crlf)).toBe(normalizeGcode(start))
    expect(isStockGcode('bambu-a1', 'machine_start_gcode', crlf)).toBe(true)
    // Stock for the A1 is not stock for another printer.
    expect(isStockGcode('bambu-x1-carbon', 'machine_start_gcode', start)).toBe(false)
    expect(isStockGcode(undefined, 'machine_start_gcode', start)).toBe(false)
  })

  it('knows versions Bambu Studio and OrcaSlicer shipped before', async () => {
    const stock = (await import('../profiles/stock-gcode.json')).default as unknown as { models: Record<string, Record<string, string[]>> }
    expect(stock.models['bambu-a1']!['machine_start_gcode']!.length).toBeGreaterThan(5)
    // The text SlicerX ships is one of them.
    expect(stock.models['bambu-a1']!['machine_start_gcode']).toContain(gcodeFingerprint(start))
  })
  it('has the start G-code of every printer model whose profile carries the maker template', async () => {
    const stock = (await import('../profiles/stock-gcode.json')).default as unknown as { models: Record<string, Record<string, string[]>> }
    const machines = (await import('../../profiles/machine.json')).default as unknown as { models: Record<string, { orca?: unknown }> }
    const gcode = (await import('../../profiles/gcode.json')).default as unknown as { models: Record<string, string> }
    const makers = Object.keys(machines.models).filter((id) => machines.models[id]!.orca && (gcode.models[id] ?? '').startsWith('maker_'))
    expect(makers).toContain('elegoo-centauri-carbon')
    expect(makers.filter((id) => !(stock.models[id]?.['machine_start_gcode']?.length))).toEqual([])
    // The H3C's shipped maker G-code is known as stock before its family is in packages/profiles/gcode.json.
    expect(Object.keys(stock.models['bambu-h3c'] ?? {}).sort()).toEqual(['change_filament_gcode', 'layer_change_gcode', 'machine_end_gcode', 'machine_pause_gcode', 'machine_start_gcode', 'time_lapse_gcode'])
    // So is the P3C's, from Bambu Studio 2.9.2.
    expect(Object.keys(stock.models['bambu-p3c'] ?? {}).sort()).toEqual(['change_filament_gcode', 'layer_change_gcode', 'machine_end_gcode', 'machine_pause_gcode', 'machine_start_gcode', 'time_lapse_gcode'])
    // The MK3.5's shipped maker G-code is known as stock before its family is in packages/profiles/gcode.json.
    expect(Object.keys(stock.models['prusa-mk3.5'] ?? {}).sort()).toEqual(['before_layer_change_gcode', 'change_filament_gcode', 'layer_change_gcode', 'machine_end_gcode', 'machine_pause_gcode', 'machine_start_gcode'])
    // So is the Centauri Carbon 2's.
    expect(Object.keys(stock.models['elegoo-centauri-carbon-2'] ?? {}).sort()).toEqual(['before_layer_change_gcode', 'change_filament_gcode', 'layer_change_gcode', 'machine_end_gcode', 'machine_pause_gcode', 'machine_start_gcode'])
  })
})

describe('stock G-code of an Elegoo printer', () => {
  const cc = printerConfig('elegoo-centauri-carbon') as unknown as Record<string, string>
  const neptune = printerConfig('elegoo-neptune-4') as unknown as Record<string, string>
  const ccStart = cc['machine_start_gcode']!

  it('is in the table for each Elegoo model, the text SlicerX ships among it', async () => {
    const stock = (await import('../profiles/stock-gcode.json')).default as unknown as { models: Record<string, Record<string, string[]>> }
    for (const [id, config] of [['elegoo-centauri-carbon', cc], ['elegoo-neptune-4', neptune]] as const)
      for (const key of ['machine_start_gcode', 'machine_end_gcode']) expect(stock.models[id]![key], `${id} ${key}`).toContain(gcodeFingerprint(config[key]!))
  })

  it('is kept without asking on its own printer', () => {
    const r = reviewProjectGcode({ project: { machine_start_gcode: ccStart.replace(/\n/g, '\r\n'), machine_end_gcode: cc['machine_end_gcode'] }, profile: cc, model: 'elegoo-centauri-carbon' })
    expect(r.changes).toEqual([])
    expect(r.kept.map((k) => k.message)).toEqual(['matches the stock Elegoo Centauri Carbon start G-code', 'matches the stock Elegoo Centauri Carbon end G-code'])
  })

  it('asks when the Centauri Carbon start G-code was changed, with the added M500 flagged', () => {
    const edited = `${ccStart}\nM500 ; keep my offsets`
    const r = reviewProjectGcode({ project: { machine_start_gcode: edited }, profile: cc, model: 'elegoo-centauri-carbon' })
    expect(r.kept).toEqual([])
    expect(r.changes).toHaveLength(1)
    expect(r.changes[0]).toMatchObject({ key: 'machine_start_gcode', added: 1, removed: 0, approvable: true })
    expect(r.changes[0]!.flags.map((f) => f.code)).toEqual(['eeprom_write'])
  })

  it("asks when the Centauri Carbon's stock start G-code is sliced for a Neptune 4", () => {
    expect(isStockGcode('elegoo-centauri-carbon', 'machine_start_gcode', ccStart)).toBe(true)
    expect(isStockGcode('elegoo-neptune-4', 'machine_start_gcode', ccStart)).toBe(false)
    const r = reviewProjectGcode({ project: { machine_start_gcode: ccStart }, profile: neptune, model: 'elegoo-neptune-4' })
    expect(r.kept).toEqual([])
    expect(r.changes.map((c) => c.key)).toEqual(['machine_start_gcode'])
  })
})

describe('the fingerprint the native CLI matches', () => {
  // The same inputs and outputs as the Rust port (packages/core/cli/src/stock.rs): change both together.
  const VECTORS: [string, string, string][] = [
    ['', '', 'e3b0c44298fc1c149afbf4c8996fb924'],
    ['G28', 'G28', 'f3bfcb90d1ca0282a1cb6d92840f62cf'],
    ['G28\r\nM104 S200  \r\n\r\n\tG1 X1\t \n', 'G28\nM104 S200\n\tG1 X1', '3e43937951c5a1b09ab0214a13a44b9d'],
    ['line one\rline two\n\n\n', 'line one\nline two', 'b6858b03a6cae635deeaeab09a74e598'],
    [' \t \n  ; comment  \nM500 ; save cali data\t\n', '  ; comment\nM500 ; save cali data', 'f3e2ff0f2fbfca52cbf2e1caca795e32'],
    ['Tést ✓\nG1 X1 ; °C\n', 'Tést ✓\nG1 X1 ; °C', '845aa7a292e4642d66d4c46f61cb47ab'],
  ]
  it('normalizes and fingerprints these inputs as the Rust port does', () => {
    for (const [text, norm, fp] of VECTORS) {
      expect(normalizeGcode(text)).toBe(norm)
      expect(gcodeFingerprint(text)).toBe(fp)
    }
  })
})

describe('a project with its own G-code', () => {
  it('keeps stock text without asking', () => {
    const r = reviewProjectGcode({ project: { machine_start_gcode: start, machine_end_gcode: end }, profile: a1, model: 'bambu-a1' })
    expect(r.changes).toEqual([])
    expect(r.kept.map((k) => k.message)).toEqual(['matches the stock Bambu Lab A1 start G-code', 'matches the stock Bambu Lab A1 end G-code'])
  })

  it('shows the diff of changed text with the added M500 flagged', () => {
    const edited = start.replace('M1002 gcode_claim_action : 2', 'M1002 gcode_claim_action : 2\nM500 ; keep my offsets\nM104 S180')
    const r = reviewProjectGcode({ project: { machine_start_gcode: edited, machine_end_gcode: end }, profile: a1, model: 'bambu-a1', limits: { nozzleMaxC: 300, bedMaxC: 100 } })
    expect(r.kept.map((k) => k.key)).toEqual(['machine_end_gcode'])
    expect(r.changes).toHaveLength(1)
    const c = r.changes[0]!
    expect(c).toMatchObject({ key: 'machine_start_gcode', label: 'start G-code', added: 2, removed: 0, approvable: true, fingerprint: gcodeFingerprint(edited) })
    // Only the added line is flagged: the stock M500, M211 and M18 lines are the profile's own text.
    expect(c.flags).toEqual([{ line: 10, code: 'eeprom_write', reason: "M500 writes settings to the printer's memory", severity: 'warning' }])
    const added = c.diff.filter((d) => d.kind === 'added')
    expect(added.map((d) => d.text)).toEqual(['M500 ; keep my offsets', 'M104 S180'])
    expect(added[0]!.flags?.[0]?.code).toBe('eeprom_write')
    expect(c.diff[0]).toMatchObject({ kind: 'skip' })
    expect(c.diff.filter((d) => d.kind === 'same')).toHaveLength(6)
    expect(c.unified).toMatch(/^--- printer profile\n\+\+\+ project\n@@ -6,6 \+6,8 @@\n/)
    expect(c.unified).toMatch(/\n\+M500 ; keep my offsets\n\+M104 S180\n/)
  })

  it('cannot be approved when a line is beyond what a person may approve', () => {
    const edited = `${start}\nSAVE_CONFIG\nM104 S400`
    const c = reviewProjectGcode({ project: { machine_start_gcode: edited }, profile: a1, model: 'bambu-a1', limits: { nozzleMaxC: 300 } }).changes[0]!
    expect(c.flags.map((f) => [f.code, f.severity])).toEqual([
      ['config_save', 'error'],
      ['nozzle_over_limit', 'error'],
    ])
    expect(c.approvable).toBe(false)
  })

  it('flags a whole-section problem the profile does not have', () => {
    const c = reviewProjectGcode({ project: { machine_end_gcode: 'G1 Z10\nM140 S0' }, profile: a1, model: 'bambu-a1' }).changes[0]!
    expect(c.flags.map((f) => [f.code, f.severity])).toEqual([['end_leaves_heaters_on', 'error']])
    expect(c.approvable).toBe(false)
  })

  it('reviews per-filament G-code by filament', () => {
    const r = reviewProjectGcode({ project: { filament_start_gcode: ['; filament start gcode\n', 'M302 P1'] }, profile: { filament_start_gcode: ['; filament start gcode\n'] }, model: 'bambu-a1' })
    expect(r.kept.map((k) => k.label)).toEqual(['filament start G-code (filament 1)'])
    expect(r.changes.map((c) => [c.label, c.slot, c.flags.map((f) => f.code)])).toEqual([['filament start G-code (filament 2)', 1, ['cold_extrusion']]])
  })
})

describe("the Bambu Lab H3C maker's later end G-code", () => {
  const h3c = printerConfig('bambu-h3c') as unknown as Record<string, string>
  // The end SlicerX ships (the maker's 20261028 text) with the maker's later two-line change: a new date line and fan
  // P10 off after the remote part cooling fan.
  const later = h3c['machine_end_gcode']!
    .replace(';===== 20261028 ;=====', ';===== 20261106 ;=====')
    .replace('M106 P2 S0 ; turn off remote part cooling fan\n', 'M106 P2 S0 ; turn off remote part cooling fan\nM106 P10 S0 ; turn off remote part cooling1 fan\n')

  it('is the text the maker ships', () => {
    expect(gcodeFingerprint(later)).toBe('2f9a3f918af1f8f66678164fb171444e')
  })

  it('is stock for the H3C and kept without asking', () => {
    expect(isStockGcode('bambu-h3c', 'machine_end_gcode', later)).toBe(true)
    const r = reviewProjectGcode({ project: { machine_end_gcode: later }, profile: h3c, model: 'bambu-h3c' })
    expect(r.changes).toEqual([])
    expect(r.kept.map((k) => [k.key, k.match])).toEqual([['machine_end_gcode', 'stock']])
  })
})
