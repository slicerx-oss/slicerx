// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// What an object keeps beside its mesh, taken along when an edit makes new objects of it: the filament choices and
// settings kept by part name, the object's own settings and its volumes.
import type { AppState, PlateEntry, PlateVolumeEntry } from '../state/store'
import { partOverridesOf, sourceId } from './object-settings'
import { bounds, identity, multiply, type Mat4 } from './transform'

let seq = 0
const newVolumeId = () => `vol_${Date.now().toString(36)}k${(++seq).toString(36)}`

/** The filament choices and settings of `e` for its parts under new names: pairs of the part's name and the new one. */
export function partChoices(plate: readonly PlateEntry[], e: PlateEntry, names: readonly (readonly [from: string, to: string])[]): Pick<PlateEntry, 'slotOverrides' | 'partSettings'> {
  const settings = partOverridesOf(plate, e)
  const slotOverrides: NonNullable<PlateEntry['slotOverrides']> = {}
  const partSettings: NonNullable<PlateEntry['partSettings']> = {}
  for (const [from, to] of names) {
    const slot = e.slotOverrides?.[from]
    if (slot !== undefined) slotOverrides[to] = slot
    if (settings[from]) partSettings[to] = { ...settings[from] }
  }
  return { ...(Object.keys(slotOverrides).length ? { slotOverrides } : {}), ...(Object.keys(partSettings).length ? { partSettings } : {}) }
}

/** The project's object settings with the ones `e` prints with (an instance's are its source's) set for `ids` too. */
export function sharedSettings(s: Pick<AppState, 'objectSettings'>, e: PlateEntry, ids: readonly string[]): Partial<Pick<AppState, 'objectSettings'>> {
  const own = s.objectSettings[sourceId(e)]
  return own ? { objectSettings: { ...s.objectSettings, ...Object.fromEntries(ids.map((id) => [id, { ...own }])) } } : {}
}

/** The volumes of `e` in another object's coordinates: `into` takes a point of `e` there. */
export function volumesInto(e: PlateEntry, into: Mat4): PlateVolumeEntry[] {
  return (e.volumes ?? []).map((v) => ({ ...v, id: newVolumeId(), local: multiply(into, v.local) }))
}

/**
 * The volumes of `e` that reach a piece of it, in the piece's coordinates. A support blocker or enforcer may stand
 * under the piece without touching it, so those go by their place in X and Y.
 */
export function volumesOfPiece(e: PlateEntry, parts: PlateEntry['parts'], into: Mat4): Pick<PlateEntry, 'volumes'> {
  const piece = bounds(parts, identity())
  const volumes = volumesInto(e, into).filter((v) => {
    const b = bounds([v.part], v.local)
    const axes = v.role === 'support_blocker' || v.role === 'support_enforcer' ? [0, 1] : [0, 1, 2]
    return !b || !piece || axes.every((k) => b.max[k]! > piece.min[k]! && b.min[k]! < piece.max[k]!)
  })
  return volumes.length ? { volumes } : {}
}
