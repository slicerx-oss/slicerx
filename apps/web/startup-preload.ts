// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// src/main.tsx loads its parts one after the other before the first render, and the browser learns of each part's files
// only when its turn comes. This puts them all in the page's head, so they download together with the entry.
import { resolve } from 'node:path'
import { normalizePath, type HtmlTagDescriptor, type Plugin } from 'vite'

/** What main.tsx and the host always wait for before the first render, where the build has it. */
const AWAITED = [
  'packages/app/src/index.ts',
  'packages/app/src/features/store/index.ts',
  'packages/app/src/features/fleet/index.ts',
  'packages/app/src/features/pilot/index.ts',
  'packages/app/src/features/cloud/index.ts',
  'packages/app/src/pilot-connect/agents.ts',
  'packages/brand-icons/src/index.ts',
  'packages/ui/src/components/maker-tile.tsx',
  'apps/web/src/host/approvals.ts',
  'apps/web/src/host/link.ts',
  'apps/web/src/host/printers.ts',
  'apps/web/src/host/store.ts',
]
const SLICER = 'packages/core/web/src/index.ts'
const MESHES = 'apps/web/src/host/meshes.ts'
const MIMIR_CLOUD = 'packages/app/src/pilot-connect/browser-cloud.ts'

/** What they load later, or only in some editions or the end-to-end build. */
const LATER = [
  'packages/settings/js/index.ts',
  'editions/slicerx/packages/cloud/src/index.ts',
  'packages/app/src/features/phone/sealed.ts',
  'packages/app/src/pilot-connect/memory.ts',
  'packages/app/src/updates/updates.ts',
  'apps/web/src/host/native-test.ts',
]

export interface StartupBuild {
  /** The browser slices (SLICERX_WEB_SLICING), so the host waits for the engine's code and not the mesh keeper's. */
  slicing: boolean
  /** The edition runs mimir on mimir cloud, whose host starts with the page. */
  mimirCloud: boolean
}

/**
 * Links every file main.tsx waits for in the built page's head. The build fails when the entry loads a module that is
 * on neither list above, so a new `import()` there (or a moved file) has to be put on one.
 */
export function startupPreload(base: string, { slicing, mimirCloud }: StartupBuild): Plugin {
  const root = `${normalizePath(resolve(import.meta.dirname, '../..'))}/`
  const awaited = new Set([...AWAITED, slicing ? SLICER : MESHES, ...(mimirCloud ? [MIMIR_CLOUD] : [])])
  const known = new Set([...awaited, ...LATER, SLICER, MESHES, MIMIR_CLOUD])
  return {
    name: 'slicerx-startup-preload',
    apply: 'build',
    transformIndexHtml: {
      order: 'post',
      handler(_html, { bundle, chunk: entry }) {
        if (!bundle || !entry) return
        const linked = new Set<string>()
        const files: string[] = []
        const walk = (file: string, out?: string[]) => {
          const c = bundle[file]
          if (c?.type !== 'chunk' || linked.has(file)) return
          linked.add(file)
          out?.push(file)
          for (const f of c.imports) walk(f, out)
        }
        // Vite links these itself
        walk(entry.fileName)
        for (const file of entry.dynamicImports) {
          const c = bundle[file]
          const id = c?.type === 'chunk' && c.facadeModuleId ? normalizePath(c.facadeModuleId).replace(root, '') : file
          if (!known.has(id)) throw new Error(`apps/web/src/main.tsx loads ${id}: add it to a list in apps/web/startup-preload.ts`)
          if (awaited.has(id)) walk(file, files)
        }
        return files.map((file): HtmlTagDescriptor => ({ tag: 'link', attrs: { rel: 'modulepreload', crossorigin: true, href: `${base}${file}` }, injectTo: 'head' }))
      },
    },
  }
}
