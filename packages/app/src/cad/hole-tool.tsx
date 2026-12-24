// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The hole tool: click the wall of a round hole, say what it is for (a screw that passes, a screw that cuts its
// own thread, a heat-set insert, or a size), and the hole becomes that size in place, with a counterbore or a
// countersink for the head, as a step of the object's history. Clearance holes take the measured fit
// (plate/clearance.ts); the other sizes come from a table of usual ones (hole-sizes.ts).
import type { PickEvent } from '@slicerx/viewport'
import { Select } from '@slicerx/ui'
import { useCallback, useEffect, useState } from 'react'
import { holeFind, type Hole } from '../geom/cad'
import { toGeom } from '../geom/client'
import { useHost } from '../host'
import { clearanceFor } from '../plate/clearance'
import { cameraBus } from '../plate/tools'
import { get, set, toast, useApp } from '../state/store'
import { tuneContext } from '../calibration/tuned'
import { edgeLines } from './edges'
import { holeSpecFor, THREADS, type Head, type Purpose, type Thread } from './hole-sizes'
import { customHoleProblem } from '@slicerx/cad-history'
import { applyHole } from './holes'
import { editing, nowOf, saveStep } from './history/ops'
import { editingNumber } from './history/step-number'
import { bindNext } from './history/record'
import { Choice, close, errorText, Message, Note, num, Num, PointerHint, Row, Shell, useProbe, ToolFooter } from './panel-kit'
import { follow, useDraft, useDraftObject } from './park'
import { toolError } from './op-preview'

interface Picked {
  objectId: string
  partIndex: number
  hole: Hole
}

const mm = (v: number) => `${Number(v.toFixed(2))} mm`

/** The hole's entry rim, to draw. */
function rimOf(h: Hole) {
  const [x, y, z] = h.axis
  const [a0, a1, a2] = Math.abs(z) < 0.9 ? [0, 0, 1] : [1, 0, 0]
  const c: [number, number, number] = [y * a2 - z * a1, z * a0 - x * a2, x * a1 - y * a0]
  const l = Math.hypot(c[0], c[1], c[2]) || 1
  const r = h.diameterMm / 2
  const p: [number, number, number] = [h.entry[0] + (c[0] / l) * r, h.entry[1] + (c[1] / l) * r, h.entry[2] + (c[2] / l) * r]
  return edgeLines({ a: p, b: p, face: h.axis, center: h.entry })
}

export function HoleTool() {
  const host = useHost()
  const edit = (() => {
    const ed = editing()
    const p = ed?.step.params
    if (!ed || p?.op !== 'hole.apply') return null
    // the hole where it is now that the object may have moved
    const now = nowOf(ed.step, ed.entry.transform)
    return { index: ed.index, objectId: ed.entry.id, partIndex: Math.max(0, ed.step.part), params: p, hole: { ...p.hole, entry: now.point(p.hole.entry), axis: now.dir(p.hole.axis) } }
  })()
  const [picked, setPicked] = useDraft<Picked | null>('picked', edit ? { objectId: edit.objectId, partIndex: edit.partIndex, hole: edit.hole } : null, follow((p, now) => p && { ...p, hole: { ...p.hole, entry: now.point(p.hole.entry), axis: now.dir(p.hole.axis) } }))
  useDraftObject(picked?.objectId)
  const [purpose, setPurpose] = useDraft<Purpose>('purpose', edit ? 'custom' : 'clearance')
  const [thread, setThread] = useDraft<Thread>('thread', 'M3')
  const [head, setHead] = useDraft<Head>('head', 'none')
  const [custom, setCustom] = useDraft('custom', edit ? String(edit.params.spec.diameterMm) : '')
  const [note, setNote] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const fitMm = useApp((s) => clearanceFor(s).mm)
  const fitWords = useApp((s) => clearanceFor(s).words)
  const fitMeasured = useApp((s) => clearanceFor(s).measured)
  const nozzleMm = useApp((s) => tuneContext(s).nozzleMm)

  useEffect(() => {
    cameraBus()?.guides?.({ lines: picked ? rimOf(picked.hole) : [], points: [] })
    return () => cameraBus()?.guides?.({ lines: [], points: [] })
  }, [picked])

  const onPick = useCallback((hit: PickEvent) => {
    if (!hit.objectId || hit.triangle === null || !hit.point) return
    const objectId = hit.objectId
    const partIndex = hit.partIndex ?? 0
    const e = get().plate.find((p) => p.id === objectId)
    const part = e?.parts[partIndex]
    if (!e || !part) return
    setNote(null)
    holeFind({ mesh: toGeom(part), transform: e.transform }, { triangle: hit.triangle, at: hit.point }).then(
      (hole) => setPicked({ objectId, partIndex, hole }),
      (err: unknown) => setNote(errorText(err)),
    )
  }, [])
  useProbe(onPick, false)

  const customMm = num(custom)
  const choice = purpose === 'custom' ? { purpose, thread, head, customMm, ...(edit ? { was: edit.params.spec } : {}) } : { purpose, thread, head }
  const ready = picked !== null && (purpose !== 'custom' || (Number.isFinite(customMm) && customMm > 0))
  // Too small to print: Make hole stays off and says why, and nothing is asked of the engine.
  const tooSmall = purpose === 'custom' && Number.isFinite(customMm) && customMm > 0 ? customHoleProblem(customMm, nozzleMm) : null
  const sized = picked && ready ? holeSpecFor(choice, { mm: fitMm, measured: fitMeasured, words: fitWords }, picked.hole) : null

  const apply = async () => {
    if (!picked || !sized || busy) return
    if (tooSmall) return void setNote(tooSmall)
    setBusy(true)
    setNote(null)
    try {
      const params = { op: 'hole.apply' as const, hole: picked.hole, spec: sized.spec, label: sized.label }
      bindNext(purpose === 'custom' ? custom : undefined)
      if (edit) {
        const said = await saveStep(host.slicer, params)
        toast(said.message, said.warn ? 'warn' : 'ok')
        set({ objectTool: null })
        return
      }
      const r = await applyHole(host.slicer, picked.objectId, picked.partIndex, params)
      toast(r.message, r.warn ? 'warn' : 'ok')
      setPicked(null)
      return true
    } catch (err) {
      setNote(toolError(err, purpose === 'custom' ? { diameterMm: customMm } : {}))
    } finally {
      setBusy(false)
    }
  }

  const h = picked?.hole
  return (
    <Shell title="Hole" column="grown" aside={edit ? `Editing step ${editingNumber(edit.index)}` : h ? `${mm(h.diameterMm)}, ${h.through ? 'through' : `${mm(h.depthMm)} deep`}` : 'No hole yet'}>
      <PointerHint text={h ? 'Click another hole to change that one instead.' : 'Click the wall of a round hole.'} />
      <Choice
        id="hole-purpose"
        label="Kind"
        ariaLabel="What the hole is for"
        value={purpose}
        onChange={setPurpose}
        options={[
          { value: 'clearance', label: 'Through' },
          { value: 'tap', label: 'Tapped' },
          { value: 'insert', label: 'Insert' },
          { value: 'custom', label: 'Custom' },
        ]}
      />
      {purpose === 'custom' ? (
        <Num id="hole-diameter" label="Diameter" unit="mm" value={custom} onChange={setCustom} onEnter={() => void apply()} />
      ) : (
        <Row label="Screw" htmlFor="hole-thread">
          <Select id="hole-thread" size="sm" aria-label="Screw size" value={thread} onChange={(ev) => setThread(ev.target.value as Thread)}>
            {THREADS.map((t) => (
              <option key={t} value={t}>{t}</option>
            ))}
          </Select>
        </Row>
      )}
      {purpose === 'clearance' ? <Choice id="hole-head" label="Head" ariaLabel="Screw head" value={head} onChange={setHead} options={[{ value: 'none', label: 'None' }, { value: 'counterbore', label: 'Counterbore' }, { value: 'countersink', label: 'Countersink' }]} /> : null}
      {sized && !tooSmall ? (
        <Note testId="hole-size-words">
          {sized.words.map((w) => (
            <span key={w} className="tp-line">{w}</span>
          ))}
        </Note>
      ) : null}
      {note || tooSmall ? <Message text={(note ?? tooSmall)!} /> : null}
      <ToolFooter verb="Make hole" onApply={apply} busy={busy} disabled={!picked || !sized || tooSmall !== null} repeat={!edit} />
    </Shell>
  )
}
