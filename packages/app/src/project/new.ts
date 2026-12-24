// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// A new, empty project: one empty plate, no undo history and no file. Print settings, the printer and
// the filament stay as they are, the same as a new project in OrcaSlicer, except what an opened project brought.
import { history } from '../plate/history'
import { cancelSlice } from '../state/actions'
import { get, set } from '../state/store'
import { freshVary } from '../lib/sleipnir-default'
import { forgetWaiting, releaseKeptBodies } from '../cad/waiting'
import { setLockedSession } from './locked-session'
import { forgetPlans } from './plans-source'
import { confirmDiscard, markClean, setKeptRow } from './unsaved'

export function clearProject(): void {
  // Designs a design host keeps waiting for a first body belong to the project that is going: none can land now.
  forgetWaiting()
  // So does a mimir plan approved and not started: the next project neither saves it nor finishes it.
  forgetPlans()
  // A slice still running is for a plate that is going: it stops, so the next design does not wait for the slicer.
  cancelSlice({ quiet: true })
  // The project's printer goes with it, and so do the settings and machine G-code the project brought: the plate
  // returns to the printer chosen before, with its own settings.
  const pp = get().projectPrinter
  if (pp) {
    const brought = new Set([...pp.gcodeKeys, ...(get().projectSettings?.keys ?? [])])
    const off = (o: Record<string, unknown>) => Object.fromEntries(Object.entries(o).filter(([k]) => !brought.has(k)))
    set((s) => ({ overrides: off(s.overrides) as typeof s.overrides, vouchedGcode: off(s.vouchedGcode) as typeof s.vouchedGcode, projectPrinter: null, ...(s.printerId === 'project-printer' ? { printerId: pp.previousPrinterId } : {}) }))
  }
  // On any printer, the print settings the project changed go back to what the person had before it opened, so an old
  // project's values never reach the next one.
  const prior = get().projectSettings?.prior
  if (prior && Object.keys(prior).length) {
    set((s) => {
      const overrides = { ...s.overrides }
      for (const [k, v] of Object.entries(prior)) {
        if (v === null) delete overrides[k]
        else overrides[k] = v
      }
      return { overrides }
    })
  }
  // A new project is a fresh plate: sleipnir comes back on unless the person chose otherwise.
  set((s) => ({ easy: { ...s.easy, varyLayerHeight: freshVary(s) } }))
  set({
    plate: [],
    plates: [{ id: 'plate-1', name: 'Plate 1', objects: [], settings: {} }],
    activePlate: 'plate-1',
    selection: null,
    selectedIds: [],
    layerMarks: {},
    objectSettings: {},
    historyEdit: null,
    timeline: { bodies: [], items: [], marker: 0 },
    rollback: null,
    parked: null,
    slice: { status: 'idle' },
    sliceHeld: false,
    heldByOpenedProject: false,
    preview: null,
    // A norn comparison belongs to the project it was made on: its Undo would put that project's settings into the next.
    norn: { pick: null, before: null, ghost: false },
    projectFile: null,
    // A project's G-code waiting for a choice goes with the project; G-code already chosen is a print setting and stays.
    projectGcode: null,
    projectScriptReviews: null,
    projectSettings: null,
    projectImport: null,
    projectOpenAsk: null,
    // the next plate's flush volumes come from its slots again, and a tower the project placed goes back to auto
    projectFlush: null,
    ...(get().towerFromProject ? { tower: { auto: true, x: 0, y: 0 }, towerFromProject: false, projectTowers: {} } : {}),
    namedValues: [],
    mixes: [],
    fileSlotColors: [],
    fileSlotVendors: [],
    fileSlotTypes: [],
    // A resume plan belongs to the failed job: the next project slices from its first layer.
    resume: null,
  })
  history().clear()
  // The solids the designs' replays kept go with them: no undo can bring those designs back now.
  releaseKeptBodies()
  setKeptRow(null)
  // A locked project's key seals that project only. An open of a locked file sets its own once this is done.
  setLockedSession(null)
  markClean()
}

/** Starts a new project after asking about unsaved changes. Resolves false when the person canceled. */
export async function newProject(): Promise<boolean> {
  if (!(await confirmDiscard('start a new project'))) return false
  clearProject()
  return true
}
