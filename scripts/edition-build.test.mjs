// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { chmodSync, cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { delimiter, join, resolve } from 'node:path'
import { test } from 'node:test'

const root = resolve(import.meta.dirname, '..')
const run = (...args) => spawnSync('node', ['scripts/edition-build.mjs', ...args], { cwd: root, encoding: 'utf8' })

test('edition-build passes the config to every step', () => {
  const config = 'packages/edition-config/fixtures/acme/acme.json'
  const desktop = run(config, '--target', 'desktop', '--dry-run')
  assert.equal(desktop.status, 0, desktop.stderr)
  const lines = desktop.stdout.trim().split('\n')
  assert.match(lines[0], /check .*acme\.json$/)
  assert.match(lines[1], /build:wasm$/)
  assert.match(lines[2], /geom-build .*acme\.json$/)
  assert.match(lines[3], /tauri .*acme\.json desktop src-tauri\/gen\/edition\.conf\.json$/)
  assert.match(lines[4], /tauri build --config src-tauri\/gen\/edition\.conf\.json$/)

  const web = run(config, '--target', 'web', '--skip-wasm', '--dry-run')
  assert.equal(web.status, 0, web.stderr)
  assert.deepEqual(web.stdout.trim().split('\n').map((l) => l.split(':')[1].trim()), ['check the config', 'build the browser app'])
})

test('edition-build refuses a missing config or an unknown target', () => {
  assert.equal(run('editions/nope/edition.config.ts', '--dry-run').status, 1)
  assert.equal(run('packages/edition-config/fixtures/acme/acme.json', '--target', 'phone').status, 2)
  assert.equal(run().status, 2)
})

// Windows runs these commands through its shell. Here the scripts are told they are on Windows and get sh for that shell,
// which splits a command line at spaces and reads double quotes as cmd.exe does. `stub` is the command they call; it
// writes its arguments to <dir>/args, one per line.
function onWindows(stub, use) {
  const dir = mkdtempSync(join(tmpdir(), 'sx edition '))
  try {
    cpSync(join(root, 'packages/edition-config/fixtures/acme'), dir, { recursive: true })
    writeFileSync(join(dir, stub), '#!/bin/sh\nfor a in "$@"; do echo "$a"; done > "$(dirname "$0")/args"\n')
    chmodSync(join(dir, stub), 0o755)
    const windows = "data:text/javascript,Object.defineProperty(process,'platform',{value:'win32'})"
    const env = { ...process.env, PATH: `${dir}${delimiter}${process.env.PATH}`, comspec: '/bin/sh' }
    use(dir, (...args) => {
      const r = spawnSync('node', ['--import', windows, ...args], { cwd: root, env, encoding: 'utf8' })
      assert.equal(r.status, 0, r.stderr)
      return { stdout: r.stdout, args: readFileSync(join(dir, 'args'), 'utf8').trim().split('\n') }
    })
  } finally { rmSync(dir, { recursive: true, force: true }) }
}
const skip = process.platform === 'win32'

test('edition-build on Windows takes a config from a folder with a space in its name', { skip }, () => {
  onWindows('pnpm', (dir, node) => {
    const r = node('scripts/edition-build.mjs', join(dir, 'acme.json'), '--target', 'web', '--skip-wasm')
    assert.match(r.stdout, /edition config is valid/)
    assert.deepEqual(r.args, ['--filter', '@slicerx/web', 'build'])
  })
})

test('the desktop icons on Windows come from a folder with a space in its name', { skip }, () => {
  onWindows('tauri', (dir, node) => {
    const r = node('packages/edition-config/src/cli.ts', 'tauri', join(dir, 'acme.json'), 'desktop', join(dir, 'src-tauri/gen/edition.conf.json'))
    assert.deepEqual(r.args.slice(0, 3), ['icon', join(dir, 'icon.png'), '--output'])
    assert.equal(r.args.length, 4)
  })
})
