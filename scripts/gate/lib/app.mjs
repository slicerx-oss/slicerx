// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Starts a bridge build of the desktop app for a gate run, connects the running-app MCP server (packages/app-bridge)
// to it over stdio, and stops the app by its process id. The same on Windows, macOS and Linux. The connection file
// with the per-run token lives in a temporary folder, never in the report folder, and goes when the run ends.
// Crash reports stay on this computer: the app writes them into the run's own profile and never sends them, and the
// gate copies any left at the end into the report folder.
import { spawn, spawnSync } from 'node:child_process'
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, statSync } from 'node:fs'
import { createRequire } from 'node:module'
import { createServer } from 'node:net'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'
import { removeTemp, sleep } from './util.mjs'

export const repo = resolve(import.meta.dirname, '../../..')
const win = process.platform === 'win32'

/** The executable to start: the path given, or inside a macOS .app bundle its Contents/MacOS program. */
export function appExecutable(app) {
  const p = resolve(app)
  if (p.endsWith('.app') && existsSync(p) && statSync(p).isDirectory()) {
    const dir = join(p, 'Contents', 'MacOS')
    const names = readdirSync(dir)
    const main = names.find((n) => n === 'slicerx') ?? names[0]
    if (!main) throw new Error(`${p} has no program in Contents/MacOS`)
    return join(dir, main)
  }
  return p
}

/** How many processes run this exact executable. The app is single-instance, so a running copy would take our launch over. */
export function runningCopies(exe) {
  if (win) {
    const r = spawnSync('powershell', ['-NoProfile', '-Command', `@(Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq '${exe.replace(/'/g, "''")}' }).Count`], { encoding: 'utf8' })
    return Number(r.stdout.trim()) || 0
  }
  const r = spawnSync('ps', ['-axo', 'pid=,command='], { encoding: 'utf8' })
  return (r.stdout ?? '').split('\n').filter((l) => l.trim().split(/\s+/)[1] === exe).length
}

/** A loopback port no one listens on right now, as the system hands one out. */
export function freePort() {
  return new Promise((resolve, reject) => {
    const srv = createServer()
    srv.once('error', reject)
    srv.listen(0, '127.0.0.1', () => {
      const { port } = srv.address()
      srv.close(() => resolve(port))
    })
  })
}

/** How long the gate waits for a started app's connection file by default, in seconds (`--wait-start`). */
export const START_WAIT_S = 180

/**
 * Waits until `file` exists, `gone()` says the process has ended, or `timeoutMs` runs out. True when the file is there.
 * A loaded machine (a CI run sharing it, the page drawn on the processor) can take half a minute or more to start.
 */
export async function waitForFile(file, { timeoutMs, gone = () => false, everyMs = 250 }) {
  const until = Date.now() + timeoutMs
  for (;;) {
    if (existsSync(file)) return true
    if (gone() || Date.now() >= until) return existsSync(file)
    await sleep(everyMs)
  }
}

/**
 * The environment a gate run starts the app with. `fresh` is the run's profile folder. The bridge listens on a port of
 * its own and writes its connection file to `tokenFile`. Crash reports go to the profile's own crash-reports folder and
 * are never sent (SX_CRASH_REPORTS_DIR and SX_CRASH_REPORTS_LOCAL, read by the shell's crash.rs), so a report from a
 * run the gate stopped neither reaches the public bug channel nor carries over to the next run on the machine.
 */
export function appEnv({ base = process.env, extraEnv = {}, tokenFile, fresh, platform = process.platform }) {
  const env = { ...base, ...extraEnv, SX_AGENT_BRIDGE_PORT: '0', SX_AGENT_BRIDGE_TOKEN_FILE: tokenFile, SX_CRASH_REPORTS_LOCAL: '1', SX_CRASH_REPORTS_DIR: crashDir(fresh) }
  // A fresh profile shows first run and reads nothing of anyone's own app state. Windows keeps the web profile where
  // WEBVIEW2_USER_DATA_FOLDER says; Linux keeps the app's data and WebKitGTK's under the XDG folders. macOS has no
  // such switch: there the bridge build's own data folder is used as it is (docs/release-gate.md).
  if (platform === 'win32') env.WEBVIEW2_USER_DATA_FOLDER = join(fresh, 'webview2')
  else if (platform === 'linux') {
    env.XDG_DATA_HOME = join(fresh, 'data')
    env.XDG_CONFIG_HOME = join(fresh, 'config')
    env.XDG_CACHE_HOME = join(fresh, 'cache')
  }
  return env
}

/** Where the app started on the profile `fresh` writes its crash reports. */
export function crashDir(fresh) {
  return join(fresh, 'crash-reports')
}

/**
 * Copies the crash reports the app left in `from` into `<out>/crash-reports`, and returns each one's file and title,
 * oldest first by name. The app writes them as crash-<time>-<pid>-<n>.json (crash.rs).
 */
export function keepCrashReports(from, out) {
  let names
  try {
    names = readdirSync(from).filter((n) => /^crash-.*\.json$/.test(n)).sort()
  } catch {
    return []
  }
  if (!names.length) return []
  const to = join(out, 'crash-reports')
  mkdirSync(to, { recursive: true })
  return names.map((file) => {
    copyFileSync(join(from, file), join(to, file))
    let title = ''
    try {
      title = String(JSON.parse(readFileSync(join(from, file), 'utf8')).title ?? '')
    } catch {
      // a half-written file is kept as it is, without a title
    }
    return { file, title }
  })
}

/**
 * Starts the app with the bridge on a free port and a fresh web profile (unless `profile` names one to reuse), and
 * waits up to `waitS` seconds for its connection file. `extraEnv` adds variables for the app (scenario w's watch timings). Returns
 * { pid, tokenFile, env, stop, stderr }, where `env` is the environment the app got, without the token file's path.
 * `stop({ crashesTo })` stops the app, copies the crash reports it left into that report folder, and resolves to
 * { stopped, crashes }.
 */
export async function startApp({ app, profile, log, extraEnv = {}, waitS = START_WAIT_S }) {
  const exe = appExecutable(app)
  if (!existsSync(exe)) throw new Error(`no app at ${exe}; build it with pnpm --filter @slicerx/desktop build:bridge`)
  if (runningCopies(exe) > 0) throw new Error(`${exe} is already running; quit it first (the app is single-instance)`)
  const work = mkdtempSync(join(tmpdir(), 'sx-gate-'))
  const tokenFile = join(work, 'agent-bridge.json')
  const fresh = profile ? resolve(profile) : join(work, 'profile')
  const env = appEnv({ extraEnv, tokenFile, fresh })
  const child = spawn(exe, [], { env, stdio: ['ignore', 'ignore', 'pipe'], detached: false })
  let stderr = ''
  child.stderr.on('data', (d) => (stderr = (stderr + d).slice(-8000)))
  log?.(`started ${exe} as pid ${child.pid}`)
  const started = Date.now()
  await waitForFile(tokenFile, { timeoutMs: waitS * 1000, gone: () => child.exitCode !== null || child.signalCode !== null })
  const stop = async ({ crashesTo } = {}) => {
    // Stopped by its own process id, never by name.
    if (child.exitCode === null && child.signalCode === null) {
      if (win) spawnSync('taskkill', ['/PID', String(child.pid), '/T', '/F'], { stdio: 'ignore' })
      else {
        child.kill('SIGTERM')
        for (let i = 0; i < 20 && child.exitCode === null && child.signalCode === null; i++) await sleep(250)
        if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL')
      }
    }
    for (let i = 0; i < 20 && child.exitCode === null && child.signalCode === null; i++) await sleep(250)
    const stopped = child.exitCode !== null || child.signalCode !== null
    removeTemp(tokenFile, { log })
    // kept before the profile goes, so a stop the gate caused (a timeout, a kill) shows in the report
    const crashes = crashesTo ? keepCrashReports(crashDir(fresh), crashesTo) : []
    // one that will not go is named in the log and left; it never fails a run whose checks passed
    if (!profile) removeTemp(work, { log })
    return { stopped, crashes }
  }
  if (!existsSync(tokenFile)) {
    await stop()
    throw new Error(`the app wrote no connection file in ${Math.round((Date.now() - started) / 1000)} s (exit ${child.exitCode}; --wait-start sets the limit, ${waitS} s now); its last output: ${stderr.slice(-400)}`)
  }
  const { SX_AGENT_BRIDGE_TOKEN_FILE: _token, ...seen } = env
  return { pid: child.pid, exe, tokenFile, env: seen, stop, stderr: () => stderr }
}

/** The MCP SDK as packages/app-bridge resolves it, so the gate adds no dependency of its own. */
async function sdk() {
  const require = createRequire(join(repo, 'packages', 'app-bridge', 'package.json'))
  const load = (p) => import(pathToFileURL(require.resolve(p)).href)
  const [client, stdio] = await Promise.all([load('@modelcontextprotocol/sdk/client/index.js'), load('@modelcontextprotocol/sdk/client/stdio.js')])
  return { Client: client.Client, StdioClientTransport: stdio.StdioClientTransport }
}

/**
 * Connects the running-app MCP server to the app whose connection file is `tokenFile`. `call(tool, args)` resolves
 * to { data, error, content }; it never throws for a tool's own error.
 */
export async function connectBridge(tokenFile) {
  const { Client, StdioClientTransport } = await sdk()
  const client = new Client({ name: 'slicerx-release-gate', version: '1' })
  await client.connect(new StdioClientTransport({ command: process.execPath, args: [join(repo, 'packages', 'app-bridge', 'src', 'cli.ts'), '--token-file', tokenFile], stderr: 'ignore' }))
  const call = async (name, args = {}) => {
    // The app gives a call its own timeoutMs; the request waits a minute longer than that.
    const own = typeof args.timeoutMs === 'number' ? args.timeoutMs : 30_000
    try {
      const r = await client.callTool({ name, arguments: args }, undefined, { timeout: own + 60_000 })
      return { data: r.structuredContent ?? null, error: r.isError ? String(r.content?.[0]?.text ?? 'error') : null, content: r.content }
    } catch (e) {
      return { data: null, error: `Error: client: ${e instanceof Error ? e.message : String(e)}`, content: [] }
    }
  }
  const { tools } = await client.listTools()
  return { call, tools: tools.map((t) => t.name), close: () => client.close().catch(() => undefined) }
}
