// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Which models in a folder need slicing: new ones, and ones changed since their last result.
import { readdir, readFile, stat } from 'node:fs/promises'
import { basename, join } from 'node:path'
import { isModel, jobName } from './slice.ts'

export interface Job {
  model: string
  name: string
  outDir: string
}

async function mtime(path: string): Promise<number | null> {
  try {
    return (await stat(path)).mtimeMs
  } catch {
    return null
  }
}

/** The file name of the model whose request is in `outDir`, or null when there is none to read. */
async function slicedModel(outDir: string): Promise<string | null> {
  try {
    const r = JSON.parse(await readFile(join(outDir, 'request.json'), 'utf8')) as { plate?: { objects?: { name?: string }[] } }
    return r.plate?.objects?.[0]?.name ?? null
  } catch {
    return null
  }
}

/** Models directly in `inDir` (not in subfolders), sorted by name, each with its own output folder: gear, then gear-2. */
export async function listJobs(inDir: string, outDir: string): Promise<Job[]> {
  const names = (await readdir(inDir, { withFileTypes: true }))
    .filter((e) => e.isFile() && isModel(e.name))
    .map((e) => e.name)
    .sort()
  // Lower case, since many file systems take Gear and gear for one folder.
  const taken = new Set<string>()
  return names.map((n) => {
    const base = jobName(n)
    let name = base
    for (let i = 2; taken.has(name.toLowerCase()); i++) name = `${base}-${i}`
    taken.add(name.toLowerCase())
    return { model: join(inDir, n), name, outDir: join(outDir, name) }
  })
}

/** True when the model has no result yet, was changed after its result was written, or the result is another model's. */
export async function isStale(job: Job): Promise<boolean> {
  const model = await mtime(job.model)
  const result = await mtime(join(job.outDir, 'result.json'))
  if (model === null || result === null || model > result) return model !== null
  const sliced = await slicedModel(job.outDir)
  return sliced !== null && sliced !== basename(job.model)
}
