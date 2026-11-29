// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The release gate's own rules, without an app: masking, bounded waits, the tower's G-code check, the upload model,
// the gate printer, the command line, the starter list against the starters the Vault is seeded with, and the report.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { describe, it } from 'node:test'
import { inflateRawSync } from 'node:zlib'
import { appEnv, freePort, keepCrashReports, START_WAIT_S, waitForFile } from './lib/app.mjs'
import { coaster3mf } from './lib/coaster.mjs'
import { fontFailures } from './scenarios/vault.mjs'
import { options } from './lib/options.mjs'
import { renderReport, runStatus } from './lib/report.mjs'
import { showObjects } from './scenarios/open.mjs'
import { exportOffers } from './scenarios/upload.mjs'
import { isGatePrinter, plateLoaded, waitForPlate } from './scenarios/start.mjs'
import { heaterSteps, hubDir, racePlan, WATCH_TIMINGS, watchPauseEnv } from './scenarios/watch.mjs'
import { STARTERS, TOWER } from './lib/starters.mjs'
import { mask, removeTemp, temperatureChanges, towerCheck, waitUntil } from './lib/util.mjs'

const repo = join(import.meta.dirname, '..', '..')

describe('mask', () => {
  it('hides codes, tokens, keys and callbacks, and keeps the rest', () => {
    const jwt = `eyJ${'a'.repeat(20)}.${'b'.repeat(20)}.${'c'.repeat(20)}`
    const text = mask(
      `GET https://x.supabase.co/auth/v1/verify?token=abc123&type=magiclink ${jwt} Bearer s3cr3t slicerx://auth/callback?code=9f8e7d sb_publishable_AbC-12 ${'ab'.repeat(32)} qa-win@qa.slicerx.app`,
    )
    for (const secret of ['abc123', jwt, 's3cr3t', '9f8e7d', 'AbC-12', 'ab'.repeat(32)]) assert.ok(!text.includes(secret), secret)
    assert.match(text, /verify\?token=\[masked\]/)
    assert.match(text, /slicerx:\/\/auth\/callback\?\[masked\]/)
    assert.match(text, /qa-win@qa\.slicerx\.app/)
  })
})

describe('the gate printer', () => {
  const a1 = { id: 'local-bambu-a1', vendor: 'Bambu Lab', model: 'A1', nozzleMm: 0.4 }
  it('is the A1 at 0.4 mm, even on a profile that once skipped first-run printer setup', () => {
    assert.equal(isGatePrinter({ printer: a1 }), true)
    assert.equal(isGatePrinter({ printer: { ...a1, noPrinter: true } }), true)
  })
  it('is not another printer, another nozzle or no printer at all', () => {
    assert.equal(isGatePrinter({ printer: { ...a1, model: 'P1S' } }), false)
    assert.equal(isGatePrinter({ printer: { ...a1, nozzleMm: 0.6 } }), false)
    assert.equal(isGatePrinter({ printer: { noPrinter: true } }), false)
    assert.equal(isGatePrinter({}), false)
  })
})

describe('waitUntil', () => {
  it('returns the first answer', async () => {
    let n = 0
    const r = await waitUntil(() => (++n === 3 ? 'ok' : null), { timeoutMs: 1000, everyMs: 1 })
    assert.deepEqual([r.value, r.timedOut], ['ok', false])
  })
  it('gives up when the time runs out', async () => {
    const ticks = []
    const r = await waitUntil(() => null, { timeoutMs: 30, everyMs: 5, onWait: (ms) => ticks.push(ms) })
    assert.equal(r.timedOut, true)
    assert.ok(r.waitedMs >= 30)
    assert.ok(ticks.length > 0)
  })
})

describe('the example plate before the first slice', () => {
  const fake = (states) => {
    let i = 0
    return { state: async () => states[Math.min(i++, states.length - 1)] }
  }
  const empty = { plate: { loading: false, objects: [] } }
  const loading = { plate: { loading: true, objects: [{ name: 'Layered X' }] } }
  const loaded = { plate: { loading: false, objects: [{ name: 'Layered X' }] } }

  it('is loaded only with its objects and nothing still loading', () => {
    assert.equal(plateLoaded(loaded), true)
    assert.equal(plateLoaded(empty), false)
    assert.equal(plateLoaded(loading), false)
    assert.equal(plateLoaded({}), false)
  })

  it('is waited for while the app is still loading it', async () => {
    const r = await waitForPlate(fake([empty, loading, loaded]), { timeoutMs: 1000, everyMs: 1 })
    assert.equal(r.timedOut, false)
    assert.equal(r.state, loaded)
  })

  it('gives up with the last state when it never loads', async () => {
    const r = await waitForPlate(fake([empty]), { timeoutMs: 30, everyMs: 5 })
    assert.equal(r.timedOut, true)
    assert.equal(r.state, empty)
  })
})

describe('the objects list', () => {
  /**
   * A stand-in for the gate's helpers: two panes, each open or shut, the rows in one of them (`rows`), and which panes
   * have an edge tab (none on a build or window without them).
   */
  const fake = ({ right = true, left = true, rows = 'right', tabs = ['right', 'left'] } = {}) => {
    const clicks = []
    const open = { right, left }
    const shown = () => open[rows]
    return {
      clicks,
      open,
      one: async (id) => {
        if (id === 'object-select') return { index: 0, visible: shown() }
        const side = /^edge-tab-(right|left)$/.exec(id)?.[1]
        return side && tabs.includes(side) ? { index: 0, visible: true, expanded: open[side] } : null
      },
      click: async (id, index) => {
        assert.equal(index, 0)
        clicks.push(id)
        const side = /^edge-tab-(right|left)$/.exec(id)?.[1]
        if (side) open[side] = !open[side]
      },
      waitFor: async (id) => id === 'object-select' && shown(),
    }
  }

  it('opens a shut right pane before the rows are clicked', async () => {
    const s = fake({ right: false })
    assert.deepEqual(await showObjects(s), { shown: true, opened: ['edge-tab-right'] })
    assert.deepEqual(s.clicks, ['edge-tab-right'])
  })

  it('leaves an open pane alone', async () => {
    const s = fake()
    assert.deepEqual(await showObjects(s), { shown: true, opened: [] })
    assert.deepEqual(s.clicks, [])
  })

  it('finds the rows in a shut sidebar, and shuts again the pane that did not hold them', async () => {
    const s = fake({ right: false, left: false, rows: 'left' })
    assert.deepEqual(await showObjects(s), { shown: true, opened: ['edge-tab-left'] })
    assert.deepEqual(s.clicks, ['edge-tab-right', 'edge-tab-right', 'edge-tab-left'])
    assert.deepEqual(s.open, { right: false, left: true })
  })

  it('says the rows are not on screen when no edge tab opens them', async () => {
    const s = fake({ right: false, tabs: [] })
    assert.deepEqual(await showObjects(s), { shown: false, opened: [] })
    assert.deepEqual(s.clicks, [])
  })
})

describe('the font faces', () => {
  it('passes when every face loaded, and names each one that did not', () => {
    const ok = { family: 'Inter Variable', weight: '100 900', style: 'normal', unicodeRange: 'U+0000-00FF', status: 'loaded' }
    assert.deepEqual(fontFailures([ok]), [])
    const range = 'U+0460-052F, U+1C80-1C8A, U+20B4'
    const refused = ['Hanken Grotesk Variable', 'JetBrains Mono Variable', 'Unbounded Variable'].map((family) => ({ family, weight: '100 900', style: 'normal', unicodeRange: range, status: 'error', error: 'NetworkError: A network error occurred.' }))
    assert.deepEqual(
      fontFailures([ok, ...refused]),
      refused.map((f) => `${f.family} 100 900 normal (${range}): error, NetworkError: A network error occurred.`),
    )
    assert.deepEqual(fontFailures([{ ...ok, unicodeRange: 'U+0-10FFFF', status: 'loading' }]), ['Inter Variable 100 900 normal: loading'])
  })
})

describe('the temperature tower check', () => {
  // As an A1 profile writes it: the start G-code heats and cools at its own heights, the first layer sets its own
  // temperature, then come the tower's floors, then the end G-code turns the heater off.
  const START = ['G1 Z10', 'M104 S170', 'G1 Z5', 'M104 S140', 'M109 S140', 'G1 Z0.3', 'M104 S220 ; first layer']
  const gcode = (temps, extra = '', gap = 10) =>
    [...START, ...temps.flatMap((t, i) => [`G1 Z${(1 + i * gap).toFixed(2)}`, `M104 S${t} ; floor ${i + 1}`, 'G1 X10 Y10 E1']), extra, 'M104 S0'].join('\n')
  it('reads each change with its Z', () => {
    const t = temperatureChanges(gcode([230, 225]))
    assert.deepEqual(t.map((x) => [x.cmd, x.s, x.z]), [['M104', 170, 10], ['M104', 140, 5], ['M109', 140, 5], ['M104', 220, 0.3], ['M104', 230, 1], ['M104', 225, 11], ['M104', 0, 11]])
  })
  it('passes one M104 per floor at rising Z, after the start G-code', () => {
    const r = towerCheck(gcode(TOWER.temps), TOWER.temps, TOWER.floorMm)
    assert.equal(r.ok, true, r.why)
    assert.equal(r.floors.length, 7)
    assert.deepEqual(r.before.map((t) => t.s), [170, 140, 220])
  })
  it('fails a missing floor, a stray change or floors at the wrong height', () => {
    assert.equal(towerCheck(gcode(TOWER.temps.slice(0, 6)), TOWER.temps, TOWER.floorMm).ok, false)
    assert.equal(towerCheck(gcode(TOWER.temps, 'G1 Z80\nM104 S240'), TOWER.temps, TOWER.floorMm).ok, false)
    assert.match(towerCheck(gcode(TOWER.temps, '', 6), TOWER.temps, TOWER.floorMm).why, /apart/)
  })
})

/** The entries of a zip the gate wrote, inflated, with their CRCs checked by zlib. */
function unzip(buf) {
  const end = buf.lastIndexOf(Buffer.from([0x50, 0x4b, 0x05, 0x06]))
  const count = buf.readUInt16LE(end + 10)
  let at = buf.readUInt32LE(end + 16)
  const files = {}
  for (let i = 0; i < count; i++) {
    const nameLen = buf.readUInt16LE(at + 28)
    const name = buf.subarray(at + 46, at + 46 + nameLen).toString('utf8')
    const size = buf.readUInt32LE(at + 20)
    const local = buf.readUInt32LE(at + 42)
    const start = local + 30 + buf.readUInt16LE(local + 26) + buf.readUInt16LE(local + 28)
    files[name] = inflateRawSync(buf.subarray(start, start + size)).toString('utf8')
    at += 46 + nameLen + buf.readUInt16LE(at + 30) + buf.readUInt16LE(at + 32)
  }
  return files
}

describe('the upload model', () => {
  it('is a two-part, two-color 3MF with no thumbnail, new each run', () => {
    const a = coaster3mf({ title: 'QA gate coaster <test>', seed: 1 })
    const b = coaster3mf({ title: 'QA gate coaster <test>', seed: 2 })
    const files = unzip(a.bytes)
    assert.deepEqual(Object.keys(files).sort(), ['3D/3dmodel.model', 'Metadata/model_settings.config', 'Metadata/project_settings.config', '[Content_Types].xml', '_rels/.rels'])
    assert.equal((files['3D/3dmodel.model'].match(/<mesh>/g) ?? []).length, 2)
    assert.match(files['3D/3dmodel.model'], /QA gate coaster &lt;test&gt;/)
    assert.match(files['Metadata/model_settings.config'], /name" value="Ring"\/><metadata key="extruder" value="2"/)
    assert.deepEqual(JSON.parse(files['Metadata/project_settings.config']).filament_colour, a.colors)
    assert.ok(!Object.keys(files).some((n) => /thumbnail|\.png$/i.test(n)))
    assert.notEqual(a.ringInnerMm, b.ringInnerMm)
    assert.notDeepEqual(a.bytes, b.bytes)
  })
})

describe('the wait for the app to start', () => {
  const dir = () => mkdtempSync(join(tmpdir(), 'sx-gate-test-'))
  it('returns once the connection file shows, however late within the limit', async () => {
    const d = dir()
    const file = join(d, 'agent-bridge.json')
    setTimeout(() => writeFileSync(file, '{}'), 60)
    assert.equal(await waitForFile(file, { timeoutMs: 2000, everyMs: 10 }), true)
    rmSync(d, { recursive: true, force: true })
  })
  it('gives up when the limit runs out or the app has ended', async () => {
    const d = dir()
    const file = join(d, 'agent-bridge.json')
    const started = Date.now()
    assert.equal(await waitForFile(file, { timeoutMs: 50, everyMs: 10 }), false)
    assert.ok(Date.now() - started >= 50)
    assert.equal(await waitForFile(file, { timeoutMs: 60_000, everyMs: 10, gone: () => true }), false)
    rmSync(d, { recursive: true, force: true })
  })
})

describe('crash reports in a gate run', () => {
  const tokenFile = join(tmpdir(), 'sx-gate-x', 'agent-bridge.json')
  it('start the app with them kept on this computer, in the run\'s own folder, on every platform', () => {
    for (const platform of ['win32', 'darwin', 'linux']) {
      const fresh = join(tmpdir(), `sx-gate-${platform}`, 'profile')
      // a variable from outside (or an extra one) cannot turn sending back on
      const env = appEnv({ base: { PATH: '/bin', SX_CRASH_REPORTS_LOCAL: '0' }, extraEnv: { SX_CRASH_REPORTS_LOCAL: '0' }, tokenFile, fresh, platform })
      assert.equal(env.SX_CRASH_REPORTS_LOCAL, '1', platform)
      assert.equal(env.SX_CRASH_REPORTS_DIR, join(fresh, 'crash-reports'), platform)
      assert.equal(env.SX_AGENT_BRIDGE_TOKEN_FILE, tokenFile)
      assert.equal(env.PATH, '/bin')
    }
    assert.equal(appEnv({ base: {}, tokenFile, fresh: 'p', platform: 'win32' }).WEBVIEW2_USER_DATA_FOLDER, join('p', 'webview2'))
    assert.equal(appEnv({ base: {}, tokenFile, fresh: 'p', platform: 'linux' }).XDG_DATA_HOME, join('p', 'data'))
    assert.equal(appEnv({ base: {}, tokenFile, fresh: 'p', platform: 'darwin' }).XDG_DATA_HOME, undefined)
  })
  it('the app left are copied into the report folder with their titles', () => {
    const from = mkdtempSync(join(tmpdir(), 'sx-gate-crash-'))
    const out = mkdtempSync(join(tmpdir(), 'sx-gate-out-'))
    assert.deepEqual(keepCrashReports(join(from, 'missing'), out), [])
    assert.deepEqual(keepCrashReports(from, out), [])
    writeFileSync(join(from, 'crash-2-9-0.json'), JSON.stringify({ source: 'webview', title: "The web view's page process exited", stack: '', at: 2 }))
    writeFileSync(join(from, 'crash-1-9-0.json'), '{"source":"panic","title":"Rust panic: bo')
    writeFileSync(join(from, 'notes.txt'), 'not a report')
    assert.deepEqual(keepCrashReports(from, out), [
      { file: 'crash-1-9-0.json', title: '' },
      { file: 'crash-2-9-0.json', title: "The web view's page process exited" },
    ])
    assert.deepEqual(readdirSync(join(out, 'crash-reports')).sort(), ['crash-1-9-0.json', 'crash-2-9-0.json'])
    rmSync(from, { recursive: true, force: true })
    rmSync(out, { recursive: true, force: true })
  })
})

describe('the command line', () => {
  it('runs every scenario by default and checks the account', () => {
    const o = options(['--account', 'QA-Win@qa.slicerx.app', '--platform', 'windows', '--out', 'x'])
    assert.deepEqual(o.run, ['a', 'b', 'c', 'd', 'e', 'w'])
    assert.equal(o.account, 'qa-win@qa.slicerx.app')
    assert.deepEqual([o.waitSignin, o.waitScan, o.waitReview], [10, 15, 60])
    assert.equal(o.waitStart, START_WAIT_S)
    assert.ok(START_WAIT_S >= 120, 'a loaded machine took over half a minute to start the app')
  })
  it("gives the app a hub port of the run's own unless one is named", async () => {
    assert.equal(options(['--only', 'w']).hubPort, null)
    assert.equal(options(['--only', 'w', '--hub-port', '47715']).hubPort, 47715)
    for (const bad of ['80', '70000', 'x', '4.5']) assert.throws(() => options(['--only', 'w', '--hub-port', bad]), /--hub-port is a port/, bad)
    const port = await freePort()
    assert.ok(Number.isInteger(port) && port > 0 && port < 65536, String(port))
  })
  it('takes --listing only with --only d, to rerun the tail of d on an existing listing', () => {
    const id = '8ec9afc2-4c57-4fdb-8968-962dbcaca923'
    const o = options(['--only', 'd', '--listing', id, '--account', 'qa-win@qa.slicerx.app'])
    assert.equal(o.listing, id)
    assert.deepEqual(o.run, ['d'])
    assert.equal(options(['--only', 'd', '--account', 'qa-win@qa.slicerx.app']).listing, null)
    for (const bad of [[], ['--only', 'a,d'], ['--only', 'a'], ['--skip', 'a']]) {
      assert.throws(() => options([...bad, '--listing', id, '--account', 'qa-win@qa.slicerx.app']), /--listing works only with --only d/, bad.join(' '))
    }
    assert.throws(() => options(['--only', 'd', '--listing', 'nope', '--account', 'qa-win@qa.slicerx.app']), /--listing is a listing id/)
  })
  it('takes a longer or shorter start wait in seconds, within bounds', () => {
    assert.equal(options(['--only', 'a', '--wait-start', '300']).waitStart, 300)
    assert.throws(() => options(['--only', 'a', '--wait-start', '0']), /--wait-start is seconds/)
    assert.throws(() => options(['--only', 'a', '--wait-start', 'soon']), /--wait-start is seconds/)
    assert.throws(() => options(['--only', 'a', '--wait-start', '4000']), /--wait-start is seconds/)
  })
  it('refuses addresses outside the qa domain, unknown scenarios and c or d without an account', () => {
    assert.throws(() => options(['--account', 'someone@slicerx.app']), /not a release-gate account/)
    assert.throws(() => options(['--account', 'qa@qa.slicerx.app.evil.com']), /not a release-gate account/)
    assert.throws(() => options(['--only', 'x']), /no scenario x/)
    assert.throws(() => options(['--only', 'c']), /need --account/)
    assert.throws(() => options(['--platform', 'amiga', '--only', 'a']), /windows, macos or linux/)
    assert.throws(() => options(['--only', 'e', '--account', 'qa@qa.slicerx.app', '--starters', 'nope']), /no starter nope/)
  })
  it('runs a subset without an account', () => {
    const o = options(['--only', 'a,b,w', '--wait-signin', '1'])
    assert.deepEqual(o.run, ['a', 'b', 'w'])
    assert.equal(o.account, null)
    assert.deepEqual(options(['--skip', 'c,d,e']).run, ['a', 'b', 'w'])
  })
  it('needs the account for e, which downloads the starters signed in', () => {
    assert.throws(() => options(['--only', 'e']), /scenario e downloads the starters signed in and needs --account/)
    assert.throws(() => options(['--skip', 'c,d']), /scenario e .* needs --account/)
    assert.deepEqual(options(['--only', 'e', '--account', 'qa-linux@qa.slicerx.app']).run, ['e'])
  })
  it('runs the watch pause alone, with a hub folder of its own', () => {
    const o = options(['--only', 'w', '--hub-dir', 'hub-here'])
    assert.deepEqual(o.run, ['w'])
    assert.equal(o.hubDir, resolve('hub-here'))
    assert.equal(options(['--only', 'w']).hubDir, null)
  })
})

describe('the watch pause', () => {
  it("holds a read across one hub tick and reports while it is held, inside the hub's limits", () => {
    const plan = racePlan(WATCH_TIMINGS)
    assert.ok(plan.fireAfterMs > WATCH_TIMINGS.everyMs && plan.fireAfterMs < plan.windowMs, 'the report goes after a tick has started its read, inside the hold window')
    assert.ok(plan.holdMs > plan.fireAfterMs, 'the read is still held when the report goes')
    assert.ok(plan.holdMs < 10_000, "the held read answers within the hub's status limit")
    assert.equal(watchPauseEnv(), '2000,12000,20000')
    assert.throws(() => racePlan({ everyMs: 9000, bedMs: 60_000, heatersMs: 90_000 }), /10 s status limit/)
    assert.throws(() => racePlan({ everyMs: 2000, bedMs: 5000, heatersMs: 9000 }), /bed step/)
  })

  it("finds the bridge build's hub folder on each platform", () => {
    assert.equal(hubDir({ platform: 'windows', env: { APPDATA: 'C:/Users/q/AppData/Roaming' } }), join('C:/Users/q/AppData/Roaming', 'app.slicerx.desktop.agent-bridge', 'hub'))
    assert.equal(hubDir({ platform: 'linux', env: { XDG_DATA_HOME: '/tmp/p/data' } }), join('/tmp/p/data', 'app.slicerx.desktop.agent-bridge', 'hub'))
    assert.equal(hubDir({ platform: 'macos', env: {}, home: '/Users/q' }), join('/Users/q', 'Library', 'Application Support', 'app.slicerx.desktop.agent-bridge', 'hub'))
    assert.throws(() => hubDir({ platform: 'windows', env: {} }), /APPDATA/)
  })

  it('passes the bed, then the nozzle, after a pause that a held read raced', () => {
    const log = ['set printing', 'status read held', 'pause', 'status read held', 'gcode M140 S0', 'gcode M104 S0']
    assert.deepEqual(heaterSteps(log), { ok: true, paused: true, held: true, gcode: ['gcode M140 S0', 'gcode M104 S0'], why: '' })
  })

  it('names what went wrong: no steps (the dropped pause), the wrong order, a missing nozzle step, no race', () => {
    assert.equal(heaterSteps(['status read held', 'pause']).why, 'no heater was turned off')
    assert.match(heaterSteps(['pause', 'gcode M104 S0', 'gcode M140 S0']).why, /first step was gcode M104 S0/)
    assert.equal(heaterSteps(['pause', 'gcode M140 S0']).why, 'the bed went off but the nozzle never did')
    assert.match(heaterSteps(['pause', 'gcode M140 S0', 'gcode M104 S0', 'gcode G28']).why, /unexpected G-code/)
    assert.equal(heaterSteps(['set printing']).paused, false)
    assert.equal(heaterSteps(['pause', 'status read held', 'gcode M140 S0', 'gcode M104 S0']).held, false)
  })
})

describe('the starters', () => {
  it('are the ones the Vault is seeded with, and the tower keeps its temperatures', () => {
    const src = readFileSync(join(repo, 'packages', 'app', 'scripts', 'starter-parts.ts'), 'utf8')
    const slugs = [...src.matchAll(/\bslug: '([a-z0-9-]+)'/g)].map((m) => m[1])
    assert.deepEqual([...STARTERS].sort(), ['x-mark', ...slugs].sort())
    const tower = /const TOWER_C = \[([^\]]+)\]/.exec(src)
    assert.deepEqual(tower?.[1].split(',').map((x) => Number(x.trim())), TOWER.temps)
    assert.equal(Number(/const FLOOR = (\d+(?:\.\d+)?)/.exec(src)?.[1]), TOWER.floorMm)
  })
})

describe('the report', () => {
  const run = (platform, status) => ({
    platform,
    commit: 'abc123',
    build: { file: 'slicerx.exe', sha256: 'f'.repeat(64) },
    startedAt: 't0',
    scenarios: [{ id: 'a', title: 'Vault <check>', status, steps: [{ name: 'covers', ok: status === 'PASS', detail: 'slicerx://auth/callback?code=leak' }], shots: [{ file: 'shots/a-01.png', caption: 'The Vault' }], console: ['[csp] Refused'], network: [], toasts: [] }],
  })
  it('shows every platform and scenario, escaped and masked', () => {
    const html = renderReport([run('windows', 'PASS'), run('linux', 'FAIL')], { prefix: (r) => `${r.platform}/` })
    assert.match(html, /<th>windows<\/th><th>linux<\/th>/)
    assert.match(html, /Vault &lt;check&gt;/)
    assert.match(html, /src="linux\/shots\/a-01.png"/)
    assert.ok(!html.includes('leak'))
    assert.match(html, /b-fail/)
    assert.ok(html.includes('f'.repeat(64)), 'the build hash shows as it is')
  })
  it('fails a run with any failed scenario', () => {
    assert.equal(runStatus(run('windows', 'FAIL')), 'FAIL')
    assert.equal(runStatus(run('windows', 'PASS')), 'PASS')
  })
})

let exportFake
describe('the export menus on an opened upload', () => {
  /** A stand-in app: the Add menu holds Export, and the Print button's menu has the printer's outputs. */
  const fake = (exportFake = ({ printMenu = true, exportOnTop = false, shutPane = false, stuck = false } = {}) => {
    let shut = shutPane
    const open = new Set(exportOnTop ? ['export-menu'] : [])
    const shown = { 'slice-objects-add-menu': true, ...(printMenu ? { 'slice-output-menu': true } : {}) }
    const opens = {
      'slice-objects-add-menu': ['export-menu'],
      'export-menu': ['export-save-project', 'export-locked-project', 'export-gcode-3mf', 'export-all-plates'],
      'slice-output-menu': ['slice-output-export-gcode', 'slice-output-export-3mf'],
    }
    const text = {
      'export-save-project': 'Save project sx3mf',
      'export-locked-project': 'Locked SlicerX project (.sxlock)',
      'export-gcode-3mf': 'Sliced plate as .gcode.3mf',
      'export-all-plates': 'Every plate, sliced',
      'slice-output-export-gcode': 'Export G-code',
      'slice-output-export-3mf': 'Export plate 3MF',
    }
    const clicks = []
    const checks = []
    return {
      clicks,
      checks,
      ids: async () => Object.fromEntries([...Object.keys(shown), ...open].map((k) => [k, 1])),
      one: async (id) => {
        if (id === 'edge-tab-right') return { index: 0, visible: true, expanded: !shut }
        if (id === 'object-select') return { index: 0, visible: !shut }
        if (shut && id === 'slice-objects-add-menu') return null
        return open.has(id) || shown[id] ? { visible: true, text: text[id] ?? '' } : null
      },
      stop: (name, detail) => {
        throw new Error(`stopped: ${name}: ${detail}`)
      },
      click: async (id) => {
        if (id === 'edge-tab-right') {
          clicks.push(id)
          if (!stuck) shut = !shut
          return
        }
        if (!open.has(id) && !shown[id]) throw new Error(`not_found: ${id}`)
        clicks.push(id)
        if (id !== 'export-menu') open.clear()
        for (const k of [...open]) if (k !== 'export-menu') open.delete(k)
        for (const k of opens[id] ?? []) open.add(k)
      },
      waitFor: async (id) => (id === 'object-select' ? !shut : open.has(id) || !!shown[id]),
      shot: async () => {},
      check: (name, ok) => checks.push([name, ok]),
      call: async (tool) => {
        if (tool === 'app_press_key') open.clear()
        return {}
      },
    }
  })

  it('opens Export from the Add menu and reads the Print menu too', async () => {
    const s = fake()
    const texts = await exportOffers(s)
    assert.deepEqual(s.clicks, ['slice-objects-add-menu', 'export-menu', 'slice-output-menu'])
    assert.ok(texts.includes('Sliced plate as .gcode.3mf'))
    assert.ok(texts.includes('Export plate 3MF'))
    assert.deepEqual(s.checks, [])
  })

  it('clicks Export directly where it is on screen, and skips a Print menu that is not there', async () => {
    const s = fake({ exportOnTop: true, printMenu: false })
    const texts = await exportOffers(s)
    assert.deepEqual(s.clicks, ['export-menu'])
    assert.equal(texts.length, 4)
  })
})

describe('the export menus when the side pane starts shut', () => {
  it('opens the pane through its edge tab before the Add menu is clicked', async () => {
    const s = exportFake({ shutPane: true })
    const texts = await exportOffers(s)
    assert.deepEqual(s.clicks.slice(0, 2), ['edge-tab-right', 'slice-objects-add-menu'])
    assert.ok(texts.includes('Sliced plate as .gcode.3mf'))
  })
  it('stops with a plain message naming the pane when it will not open', async () => {
    const s = exportFake({ shutPane: true, stuck: true })
    await assert.rejects(() => exportOffers(s), /side pane that holds the Objects card is shut/)
  })
})

describe('the temporary folder at the end of a run', () => {
  const run = (status) => ({ platform: 'windows', scenarios: [{ id: 'a', title: 'Vault', status, steps: [] }] })
  const refused = () => {
    throw Object.assign(new Error('EPERM, Permission denied'), { code: 'EPERM' })
  }
  it('is named in the log and left when it will not go, and a passed run still passes', () => {
    const lines = []
    const dir = join(tmpdir(), 'sx-gate-held')
    let gone
    assert.doesNotThrow(() => (gone = removeTemp(dir, { log: (l) => lines.push(l), rm: refused })))
    assert.equal(gone, false)
    assert.equal(lines.length, 1)
    assert.ok(lines[0].includes(dir), lines[0])
    assert.match(lines[0], /EPERM/)
    assert.match(lines[0], /left behind/)
    assert.equal(runStatus(run('PASS')), 'PASS')
  })
  it('leaves a failed run failed', () => {
    removeTemp(join(tmpdir(), 'sx-gate-held'), { log: () => {}, rm: refused })
    assert.equal(runStatus(run('FAIL')), 'FAIL')
  })
  it('goes with no line in the log when it can be removed', () => {
    const lines = []
    const dir = mkdtempSync(join(tmpdir(), 'sx-gate-test-'))
    writeFileSync(join(dir, 'agent-bridge.json'), '{}')
    assert.equal(removeTemp(dir, { log: (l) => lines.push(l) }), true)
    assert.equal(existsSync(dir), false)
    assert.deepEqual(lines, [])
  })
  it('is removed only through that path by the bridge run and the signed installer check', () => {
    for (const f of ['lib/app.mjs', 'installer.mjs']) {
      const src = readFileSync(join(import.meta.dirname, f), 'utf8')
      assert.ok(!/\brmSync\(/.test(src), `${f} removes a temporary file without removeTemp`)
      assert.match(src, /removeTemp\(work, \{ log \}\)/, f)
    }
  })
})

describe('the gate files', () => {
  // run.mjs loads every scenario before it starts, so one file that does not parse stops the whole gate on every
  // platform. The other tests here import only some of them.
  it('all parse', () => {
    const dir = import.meta.dirname
    const files = readdirSync(dir, { recursive: true }).filter((f) => String(f).endsWith('.mjs'))
    assert.ok(files.length > 5)
    for (const f of files) execFileSync(process.execPath, ['--check', join(dir, String(f))], { stdio: 'pipe' })
  })
})
