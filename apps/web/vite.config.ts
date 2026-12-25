// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
import { resolve } from 'node:path'
import { defineConfig } from 'vite'
import type { EditionConfig } from '@slicerx/edition-config'
import { startupPreload } from './startup-preload'
import { sharedConfig } from './vite.shared'

const base = process.env['SLICERX_WEB_BASE'] ?? '/studio/'

export default defineConfig(async ({ command }) => {
  const config = await sharedConfig(import.meta.dirname, 5173, resolve(import.meta.dirname, '../../editions/slicerx/edition.config.ts'), base, command)
  const built = (name: string): unknown => JSON.parse(String(config.define?.[name]))
  const edition = built('__SX_EDITION__') as EditionConfig
  config.plugins?.push(startupPreload(base, { slicing: built('__SX_WEB_SLICING__') === true, mimirCloud: edition.ai.keySource === 'cloud' && edition.backend.supabase !== null }))
  return config
})
