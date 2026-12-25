// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors

/**
 * The arguments for a spawn with `shell: true`, which Windows needs to start pnpm.cmd. Node joins them with spaces and
 * quotes none, so cmd.exe splits a path with a space in it: such arguments go quoted. Without a shell they stay as they are.
 */
export function shellArgs(args, shell = process.platform === 'win32') {
  return shell ? args.map((a) => (/[\s|&<>^"]/.test(a) ? `"${a.replaceAll('"', '""')}"` : a)) : args
}
