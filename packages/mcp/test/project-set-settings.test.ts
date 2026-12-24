// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The engine reads some settings a request leaves out in its own way, not as the schema's default: no smart_layer is
// fixed layers, no wall_generator on a Bambu Lab printer is classic walls, and no support gap is one layer height. So a
// project's slice sends what a client set, the schema's default too, and leaves out only what nothing set.
import { join } from 'node:path'
import { expect, it } from 'vitest'
import type { SettingValue } from '@slicerx/contracts'
import { connect, data } from './helpers'

const SET = { smart_layer: 'quality', wall_generator: 'aegis', layer_height: 0.12, support_top_z_distance: 0.2 }

it('sends the settings a client set on a project, equal to the schema default or not', async () => {
  const h = await connect()
  const sent: Record<string, SettingValue>[] = []
  const slice = h.ctx.slicer!.slice.bind(h.ctx.slicer)
  h.ctx.slicer!.slice = (job) => {
    sent.push(job.explicitConfig)
    return slice(job)
  }
  const call = async (name: string, args: Record<string, unknown> = {}) => {
    const r = await h.call(name, args)
    expect(r.isError, JSON.stringify(data(r))).not.toBe(true)
  }
  await call('slicerx_project_open', { printer: 'bambu_p1s', filament: 'pla' })
  await call('slicerx_project_add_model', { model: join(h.dir, 'cube.stl') })
  await call('slicerx_slice')
  for (const k of Object.keys(SET)) expect(sent[0], k).not.toHaveProperty(k)
  await call('slicerx_project_set_overrides', { changes: SET })
  await call('slicerx_slice')
  expect(sent[1]).toMatchObject(SET)
})
