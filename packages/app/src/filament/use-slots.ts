// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
import { useMemo } from 'react'
import { brandAccent } from '../edition'
import { useApp, type AppState } from '../state/store'
import { stripSlots } from './rail'
import { resolveSlots, type ResolvedSlot } from './slots'

// Every piece of the store resolveSlots reads. A project's tool changes add the filaments they change to; a part on a mix
// prints with the mix's two filaments. No history step open for editing: the panel lists the plate as it shows.
const read = ({ printerSlots, plates, plate, activePlate, slotSetup, slotMatch, fileSlotColors, fileSlotTypes, layerMarks, mixes }: AppState) => ({ printerSlots, plates, plate, activePlate, slotSetup, slotMatch, fileSlotColors, fileSlotTypes, layerMarks, mixes })

let kept: { from: readonly unknown[]; slots: ResolvedSlot[]; text: string } | null = null

/** resolveSlots once for everything that shows the slots, the same array for as long as they read the same. */
function keptSlots(s: AppState): ResolvedSlot[] {
  const pieces = read(s)
  // the edition's accent is a default slot's color
  const from = [...Object.values(pieces), brandAccent()]
  if (kept && from.every((v, i) => v === kept!.from[i])) return kept.slots
  const slots = resolveSlots(pieces)
  const text = JSON.stringify(slots)
  kept = { from, text, slots: kept?.text === text ? kept.slots : slots }
  return kept.slots
}

/** The slots as the panel and dialogs show them, in the colors the plate is drawn in. */
export function useResolvedSlots(): ResolvedSlot[] {
  return useApp(keptSlots)
}

/** The slots the sidebar strip and the part badges share: the project's filaments, capped to the printer's slots when it reports them. */
export function useStripSlots(): ResolvedSlot[] {
  const slots = useResolvedSlots()
  const printerCount = useApp((s) => s.printerSlots.length)
  return useMemo(() => stripSlots(slots, printerCount), [slots, printerCount])
}
