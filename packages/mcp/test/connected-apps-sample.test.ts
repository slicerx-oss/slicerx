// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The connected apps sample run as docs/integrators/connected-apps.md says, as a command. What it reads through a real
// sx-link is in link.test.ts.
import { spawnSync } from 'node:child_process'
import { copyFileSync, mkdirSync, mkdtempSync, rmSync, symlinkSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'
import { afterAll, expect, it } from 'vitest'

const dir = mkdtempSync(join(tmpdir(), 'sx-sample-'))
afterAll(() => rmSync(dir, { recursive: true, force: true }))

it('the connected apps sample starts slicerx-mcp from a folder with a space in its name', () => {
  const folder = join(dir, 'my projects')
  mkdirSync(folder)
  copyFileSync(resolve(__dirname, '../../../docs/integrators/connected-apps/read-connected-apps.mjs'), join(folder, 'read-connected-apps.mjs'))
  // stands in for the guide's npm install
  symlinkSync(resolve(__dirname, '../node_modules'), join(folder, 'node_modules'), 'junction')
  // with no server at that path, a sample that runs says so and fails
  const r = spawnSync(process.execPath, ['read-connected-apps.mjs'], { cwd: folder, env: { ...process.env, SLICERX_MCP: join(folder, 'no-server') }, encoding: 'utf8', timeout: 30_000 })
  expect(r.stderr).toMatch(/ENOENT/)
  expect(r.status).toBe(1)
})

it('an app that imports the sample can be started with any first argument', () => {
  const sample = pathToFileURL(resolve(__dirname, '../../../docs/integrators/connected-apps/read-connected-apps.mjs')).href
  const r = spawnSync(process.execPath, ['-e', `import('${sample}').then((m) => console.log(typeof m.readConnectedApps))`, 'no-such-file'], { cwd: dir, encoding: 'utf8', timeout: 30_000 })
  expect(r.stderr).toBe('')
  expect(r.stdout.trim()).toBe('function')
})
