// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The process profile a project names is the one for its printer and nozzle, as slicerx_slice_file resolves it.
import { join } from 'node:path'
import { expect, it } from 'vitest'
import type { SettingValue } from '@slicerx/contracts'
import { resolveSliceConfig } from '../src/config'
import { DataStore, resolveDataPaths } from '../src/data'
import { ProfileCatalog } from '../src/profiles'
import { connect, data } from './helpers'

const KEYS = ['outer_wall_line_width', 'sparse_infill_line_width', 'layer_height', 'outer_wall_speed']

it.each([0.4, 0.6])("slices a project's process:standard as slicerx_slice_file does, on a %s mm nozzle", async (nozzle) => {
  const h = await connect()
  const open = await h.call('slicerx_project_open', { printer: 'bambu_p1s', filament: 'pla', nozzle_diameter: nozzle, profiles: ['process:standard'] })
  expect(open.isError, JSON.stringify(data(open))).not.toBe(true)
  await h.call('slicerx_project_add_model', { model: join(h.dir, 'cube.stl') })
  const sent: Record<string, SettingValue>[] = []
  const slice = h.ctx.slicer!.slice.bind(h.ctx.slicer)
  h.ctx.slicer!.slice = (job) => {
    sent.push(job.config)
    return slice(job)
  }
  const sliced = await h.call('slicerx_slice')
  expect(sliced.isError, JSON.stringify(data(sliced))).not.toBe(true)

  const store = new DataStore(resolveDataPaths())
  const profiles = new ProfileCatalog(store)
  const names = ['printer:bambu_p1s', 'process:standard', 'filament:pla']
  await profiles.prepare(names)
  const file = resolveSliceConfig(store, profiles, names, { nozzle_diameter: nozzle }).config as Record<string, SettingValue>
  const pick = (c: Record<string, SettingValue> | undefined) => Object.fromEntries(KEYS.map((k) => [k, c?.[k]]))
  expect(pick(sent[0])).toEqual(pick(file))
})
