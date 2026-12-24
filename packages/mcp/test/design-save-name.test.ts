// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A design saves under its own name in any script, so two designs with different names never share a file.
import { mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { basename, join } from 'node:path'
import { IDENTITY, type HistoryMesh } from '@slicerx/cad-history'
import { DEFAULT_POLICY } from '@slicerx/contracts'
import { afterEach, describe, expect, it } from 'vitest'
import { designFiles, type Design } from '../src/design'
import { readZip } from '../src/zip'

const dirs: string[] = []
afterEach(() => {
  for (const d of dirs.splice(0)) rmSync(d, { recursive: true, force: true })
})

const cube: HistoryMesh = {
  name: 'Cube',
  slot: 1,
  positions: [0, 1, 2, 3, 4, 5, 6, 7].flatMap((i) => [i & 1 ? 10 : 0, i & 2 ? 10 : 0, i & 4 ? 10 : 0]),
  indices: [0, 2, 1, 1, 2, 3, 4, 5, 6, 5, 7, 6, 0, 1, 4, 1, 5, 4, 2, 6, 3, 3, 6, 7, 0, 4, 2, 2, 4, 6, 1, 3, 5, 3, 7, 5],
}
const design = (id: string, name: string): Design => ({ id, name, history: { version: 1, base: [cube], steps: [] }, transform: [...IDENTITY], parts: [cube], status: [], madeBy: {}, written: 0, redo: [] })

function files() {
  const dir = mkdtempSync(join(tmpdir(), 'slicerx-save-name-'))
  dirs.push(dir)
  return designFiles({ ...DEFAULT_POLICY, outDir: dir } as unknown as Parameters<typeof designFiles>[0], () => Promise.reject(new Error('no engine')))
}
const model = (path: string) => readZip(readFileSync(path)).text('3D/3dmodel.model') + (readZip(readFileSync(path)).text('Metadata/model_settings.config') ?? '')

describe('the file a design saves to', () => {
  it('keeps names in other scripts apart, each file holding its own design', async () => {
    const f = files()
    const names = ['花瓶', '灯座', 'ваза', 'مزهرية', 'फूलदान']
    const paths: string[] = []
    for (const [k, name] of names.entries()) paths.push((await f.save(design(`d${k}`, name), undefined)).path)
    expect(new Set(paths).size).toBe(names.length)
    expect(basename(paths[0]!)).toBe('花瓶.3mf')
    paths.forEach((p, k) => expect(model(p)).toContain(names[k]))
  })

  it('takes a file name in another script, and still leaves out what a path cannot hold', async () => {
    const f = files()
    expect(basename((await f.save(design('d1', 'Vase'), '灯座.3mf')).path)).toBe('灯座.3mf')
    expect(basename((await f.save(design('d2', 'Pen cup: 2/3'), undefined)).path)).toBe('Pen-cup-2-3.3mf')
    expect(basename((await f.save(design('d3', '???'), undefined)).path)).toBe('design.3mf')
    // a long name is cut between characters, never inside one
    expect(basename((await f.save(design('d4', `a${'𠮷'.repeat(80)}`), undefined)).path)).not.toMatch(/\p{Cs}/u)
  })
})
