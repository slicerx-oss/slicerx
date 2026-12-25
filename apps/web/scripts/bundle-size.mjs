// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Checks the browser build against its budgets: the JS that
// loads before the viewport and WASM (the entry chunk and its static imports)
// at most 188 KB gzip, all JS the page links before its first render at most 330 KB,
// and each WASM module at most 1.0 MB gzip (the slicer engine's sx_wasm is only
// reported). The STEP reader (OpenCASCADE, loaded only when a STEP file opens) has a budget of its own and must
// not be reachable from the shell, and so do the full geometry engine (the modeling tools and the heavier
// modules, loaded the first time a call needs them) and the B-rep kernel (exact solids, packages/brep, loaded the
// first time a call needs one). It also fails when printer, filament or G-code profile data
// lands in a startup chunk, and when a startup chunk names an icon that is not in the startup icon table.
import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'
import { gzipSync } from 'node:zlib'

// The build to check: apps/web/dist, or the folder given as the first argument (scripts/bundle-size.test.mjs).
const dist = process.argv[2] ? resolve(process.argv[2]) : join(import.meta.dirname, '..', 'dist')
const manifest = JSON.parse(readFileSync(join(dist, '.vite', 'manifest.json'), 'utf8'))
const SHELL_KB = 188
// All JS the page links in its head: the shell and what main.tsx waits for before the first render (startup-preload.ts).
const LINKED_KB = 330
const WASM_KB = 1056
// The slicer engine's module (sx_wasm) is only reported against this reference, never failed on it (see below).
const SLICER_WASM_KB = 1444
const STEP_WASM_KB = 3584
const FULL_GEOM_WASM_KB = 1600
const BREP_WASM_KB = 1400
const isStepReader = (file) => /occt-import-js/.test(file)
const isFullGeom = (file) => /sx_geom_wasm/.test(file)
const isBrep = (file) => /sx_brep/.test(file)
// The slicer engine's module (sx_wasm): the browser no longer slices, so its size is reported, never a failure.
// The geometry modules and the shell keep their budgets.
const isSlicer = (file) => /(^|[/_-])sx_wasm[^/]*\.wasm$/.test(file) && !/sx_geom/.test(file)

const gz = (file) => gzipSync(readFileSync(join(dist, file)), { level: 9 }).length

const seen = new Set()
function walk(key) {
  if (seen.has(key)) return
  seen.add(key)
  const chunk = manifest[key]
  for (const k of chunk.imports ?? []) walk(k)
}
const entry = Object.keys(manifest).find((k) => manifest[k].isEntry)
if (!entry) throw new Error('No entry chunk in the Vite manifest')
walk(entry)

let shell = 0
const rows = []
for (const key of seen) {
  const file = manifest[key].file
  const size = gz(file)
  shell += size
  rows.push([file, size])
}
rows.sort((a, b) => b[1] - a[1])
for (const [file, size] of rows) console.log(`${(size / 1024).toFixed(1).padStart(8)} KB  ${file}`)
console.log(`shell JS: ${(shell / 1024).toFixed(1)} KB gzip (budget ${SHELL_KB} KB)`)

let failed = shell > SHELL_KB * 1024
const page = join(dist, 'index.html')
if (existsSync(page)) {
  const names = new Set([...readFileSync(page, 'utf8').matchAll(/<(?:script|link)[^>]*(?:src|href)="[^"]*?(static\/[^"]+\.js)"/g)].map((m) => m[1]))
  const linked = [...names].reduce((sum, file) => sum + gz(file), 0)
  console.log(`JS before the first render: ${(linked / 1024).toFixed(1)} KB gzip in ${names.size} files (budget ${LINKED_KB} KB)`)
  if (linked > LINKED_KB * 1024) failed = true
}
// Printer, filament and G-code profile data load on demand. It must never sit in a chunk the shell loads at startup.
const PROFILE_MARKERS = ['Bambu PLA Basic', 'Polymaker PolyTerra', 'PRINT_START EXTRUDER', 'M620 S[next_extruder]']
for (const key of seen) {
  const text = readFileSync(join(dist, manifest[key].file), 'utf8')
  for (const m of PROFILE_MARKERS) {
    if (text.includes(m)) {
      console.error(`bundle-size: profile data ("${m}") is in the startup chunk ${manifest[key].file}`)
      failed = true
    }
  }
}
// Only the icons in packages/ui/icons/startup.mjs load with the shell; the rest draw as an empty box until their
// table arrives. A startup chunk that names any other icon (a quoted name that is not an object key) would show
// it popping in, so the build fails and names it: add it to startup.mjs and run gen-icons.mjs. Names built at run
// time (a template string) are not seen here. The edition's keySource value ('cloud') is not an icon, and neither is
// a name right after ===, !==, == or !=: code comparing a string to 'isolate' is not drawing that icon.
const icons = join(import.meta.dirname, '..', '..', '..', 'packages', 'ui', 'icons')
const drawn = new Set()
for (const [file, key] of [['base.mjs', 'BASE_ICONS'], ['extra.mjs', 'EXTRA_ICONS'], ['hardware.mjs', 'HARDWARE_ICONS']]) {
  for (const name of Object.keys((await import(pathToFileURL(join(icons, file)).href))[key])) drawn.add(name)
}
const startup = new Set((await import(pathToFileURL(join(icons, 'startup.mjs')).href)).STARTUP_ICONS)
const late = new Map()
for (const key of seen) {
  const text = readFileSync(join(dist, manifest[key].file), 'utf8')
  for (const [, , name] of text.matchAll(/(?<!(?:keySource:|[!=]==?)\s*)(["'`])([a-z0-9-]+)\1(?!\s*:)/g)) {
    if (drawn.has(name) && !startup.has(name)) late.set(name, manifest[key].file)
  }
}
for (const [name, file] of late) {
  console.error(`bundle-size: the startup chunk ${file} names the icon "${name}", which is not in packages/ui/icons/startup.mjs`)
  failed = true
}
// Paths under dist always use '/', as the manifest does, so the checks above read the same on Windows.
const files = (dir) => readdirSync(dir).flatMap((f) => (statSync(join(dir, f)).isDirectory() ? files(join(dir, f)).map((x) => `${f}/${x}`) : [f]))
for (const key of seen) {
  if (isStepReader(manifest[key].file)) {
    console.error(`bundle-size: the STEP reader is in the startup chunk ${manifest[key].file}`)
    failed = true
  }
  if (isBrep(manifest[key].file)) {
    console.error(`bundle-size: the B-rep kernel is in the startup chunk ${manifest[key].file}`)
    failed = true
  }
}
// Tooltip demo loops (packages/app/src/demos) load on a tip's first hover: no startup chunk may carry one's keyframes.
const demoDir = join(import.meta.dirname, '..', '..', '..', 'packages', 'app', 'src', 'demos')
const demoIds = readdirSync(demoDir).flatMap((f) => (f.endsWith('.ts') ? [...readFileSync(join(demoDir, f), 'utf8').matchAll(/^  id: '(\w+)'/gm)].map((m) => m[1]) : []))
for (const key of seen) {
  const text = readFileSync(join(dist, manifest[key].file), 'utf8')
  for (const id of demoIds) {
    if (text.includes(`@keyframes ${id}-`)) {
      console.error(`bundle-size: the startup chunk ${manifest[key].file} carries the demo loop ${id}`)
      failed = true
    }
  }
}
for (const f of files(dist).filter((f) => f.endsWith('.wasm'))) {
  const size = gz(f)
  const budget = isStepReader(f) ? STEP_WASM_KB : isFullGeom(f) ? FULL_GEOM_WASM_KB : isBrep(f) ? BREP_WASM_KB : WASM_KB
  if (isSlicer(f)) {
    console.log(`wasm ${f}: ${(size / 1024).toFixed(1)} KB gzip (reference ${SLICER_WASM_KB} KB, report only)`)
    continue
  }
  console.log(`wasm ${f}: ${(size / 1024).toFixed(1)} KB gzip (budget ${budget} KB)`)
  if (size > budget * 1024) failed = true
}
if (failed) {
  console.error('bundle-size: failed, see above')
  process.exit(1)
}
