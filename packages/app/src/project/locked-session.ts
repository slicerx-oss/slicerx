// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The key of the locked project that is open, so autosave and recovery write it sealed, never in the clear. Held
// in memory only (a non-extractable CryptoKey) and gone when the app closes, the plates are emptied or another project
// replaces it.
import type { SxlockFileKey } from '@slicerx/embed/sxlock'

let open: SxlockFileKey | null = null
/** The key of a locked project whose plates were emptied, for as long as undo or a paste can bring its objects back. */
let aside: SxlockFileKey | null = null

export function lockedSession(): SxlockFileKey | null {
  return open
}

export function setLockedSession(key: SxlockFileKey | null): void {
  open = key
  aside = null
}

/** The plates were emptied: what comes next is not the locked project, unless its objects come back. */
export function setLockedAside(): void {
  aside = open ?? aside
  open = null
}

/** Objects came back from undo, redo or the clipboard: they can be the locked project's, so its key is used again. */
export function resumeLockedSession(): void {
  open ??= aside
}
