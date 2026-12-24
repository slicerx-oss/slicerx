// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The approval dialog holds one card. Whoever asks goes through here, so a card that comes up on its own (a finished
// print's spools, a call mimir makes) waits for the one on screen instead of taking its place: a replaced card could
// never be answered, and what asked for it would wait forever.
import { appStore, get, set, type PendingApproval } from './store'

/**
 * How long the dialog stays closed before a card that waited shows. It opens anew, with focus on its title, so the second
 * click of a double click or a held Enter on the last card's Approve never approves this one.
 */
const NEXT_CARD_MS = 400

/** Shows the card `make` gives, now or once the card on screen is answered. `make` runs when the card shows. */
export function showApproval(make: () => PendingApproval): void {
  if (!get().approval) return void set({ approval: make() })
  const off = appStore.subscribe(() => {
    if (get().approval) return
    off()
    // another card may take the place first: then this one waits again
    setTimeout(() => showApproval(make), NEXT_CARD_MS)
  })
}
