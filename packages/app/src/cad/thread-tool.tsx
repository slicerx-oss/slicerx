// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The thread tool: click the wall of a round hole or the side of a rod or boss, pick an ISO size (the one that
// suits it comes first), and the thread is cut in place as a step of the object's history. The clearance is the
// measured fit (plate/clearance.ts), at most a quarter of the pitch (thread-spec.ts).
import type { PickEvent } from '@slicerx/viewport'
import { Select } from '@slicerx/ui'
import { useCallback, useEffect, useState } from 'react'
import { threadFind, type ThreadTarget } from '../geom/cad'
import { toGeom } from '../geom/client'
import { useHost } from '../host'
import { clearanceFor } from '../plate/clearance'
import { cameraBus } from '../plate/tools'
import { get, set, toast, useApp } from '../state/store'
import { edgeLines } from './edges'
import { applyThread } from './holes'
import { editing, nowOf, saveStep } from './history/ops'
import { editingNumber } from './history/step-number'
import { bindNext } from './history/record'
import { close, errorText, Message, Note, num, Num, PointerHint, Row, Shell, useProbe, ToolFooter } from './panel-kit'
import { follow, useDraft, useDraftObject } from './park'
import { toolError } from './op-preview'
import { threadSpecFor } from './thread-spec'
import { threadLengthProblem } from '@slicerx/cad-history'

interface Picked {
  objectId: string
  partIndex: number
  target: ThreadTarget
}

const mm = (v: number) => `${Number(v.toFixed(2))} mm`

/** The rim the thread starts at, to draw. */
function rimOf(t: ThreadTarget) {
  const [x, y, z] = t.axis
  const [a0, a1, a2] = Math.abs(z) < 0.9 ? [0, 0, 1] : [1, 0, 0]
  const c: [number, number, number] = [y * a2 - z * a1, z * a0 - x * a2, x * a1 - y * a0]
  const l = Math.hypot(c[0], c[1], c[2]) || 1
  const r = t.diameterMm / 2
  const p: [number, number, number] = [t.start[0] + (c[0] / l) * r, t.start[1] + (c[1] / l) * r, t.start[2] + (c[2] / l) * r]
  return edgeLines({ a: p, b: p, face: t.axis, center: t.start })
}

export function ThreadTool() {
  const host = useHost()
  const edit = (() => {
    const ed = editing()
    const p = ed?.step.params
    if (!ed || p?.op !== 'thread.apply') return null
    // the hole or rod where it is now that the object may have moved
    const now = nowOf(ed.step, ed.entry.transform)
    return { index: ed.index, objectId: ed.entry.id, partIndex: Math.max(0, ed.step.part), params: p, thread: { ...p.thread, start: now.point(p.thread.start), axis: now.dir(p.thread.axis) } }
  })()
  const [picked, setPicked] = useDraft<Picked | null>('picked', null, follow((p, now) => p && { ...p, target: { ...p.target, start: now.point(p.target.start), axis: now.dir(p.target.axis) } }))
  useDraftObject(picked?.objectId ?? edit?.objectId)
  const [size, setSize] = useDraft('size', edit?.params.spec.size ?? '')
  const [length, setLength] = useDraft('length', edit?.params.spec.lengthMm !== undefined ? String(edit.params.spec.lengthMm) : '')
  const [note, setNote] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const fitMm = useApp((s) => clearanceFor(s).mm)
  const fitWords = useApp((s) => clearanceFor(s).words)
  const fitMeasured = useApp((s) => clearanceFor(s).measured)

  useEffect(() => {
    cameraBus()?.guides?.({ lines: picked ? rimOf(picked.target) : [], points: [] })
    return () => cameraBus()?.guides?.({ lines: [], points: [] })
  }, [picked])

  const find = useCallback((objectId: string, partIndex: number, triangle: number, at: [number, number, number]) => {
    const e = get().plate.find((p) => p.id === objectId)
    const part = e?.parts[partIndex]
    if (!e || !part) return
    setNote(null)
    threadFind({ mesh: toGeom(part), transform: e.transform }, { triangle, at }).then(
      (target) => {
        setPicked({ objectId, partIndex, target })
        setSize(target.suggested)
      },
      (err: unknown) => setNote(errorText(err)),
    )
  }, [])

  const onPick = useCallback((hit: PickEvent) => {
    if (!hit.objectId || hit.triangle === null || !hit.point) return
    find(hit.objectId, hit.partIndex ?? 0, hit.triangle, hit.point)
  }, [find])
  useProbe(onPick, false)

  // Editing a step: the sizes come with a find, so the list shows once the hole or rod is clicked again.
  const sizes = picked?.target.sizes ?? []
  const lengthMm = length.trim() === '' ? undefined : num(length)
  const fit = { mm: fitMm, measured: fitMeasured, words: fitWords }
  const target: ThreadTarget | null = picked?.target ?? (edit ? { ...edit.thread, suggested: edit.params.spec.size, sizes: [] } : null)
  const sized = picked && size ? threadSpecFor(picked.target, lengthMm === undefined ? { size } : { size, lengthMm }, fit) : null

  const apply = async () => {
    if (busy || !target) return
    // A length the engine would cut short says the most instead, before anything runs.
    const problem = threadLengthProblem(lengthMm, target)
    if (problem) return void setNote(problem)
    setBusy(true)
    setNote(null)
    try {
      const { suggested: _s, sizes: _all, ...place } = target
      bindNext(length)
      if (edit) {
        const spec = sized?.spec ?? { ...edit.params.spec, ...(lengthMm !== undefined ? { lengthMm } : {}) }
        const said = await saveStep(host.slicer, { op: 'thread.apply', thread: place, spec, label: sized?.label ?? edit.params.label })
        toast(said.message, said.warn ? 'warn' : 'ok')
        set({ objectTool: null })
        return
      }
      if (!picked || !sized) return
      const r = await applyThread(host.slicer, picked.objectId, picked.partIndex, { op: 'thread.apply', thread: place, spec: sized.spec, label: sized.label })
      toast(r.message, r.warn ? 'warn' : 'ok')
      setPicked(null)
      return true
    } catch (err) {
      setNote(toolError(err, { lengthMm }))
    } finally {
      setBusy(false)
    }
  }

  const t = target
  return (
    <Shell title="Thread" aside={edit ? `Editing step ${editingNumber(edit.index)}` : t ? `${t.internal ? 'Hole' : 'Rod'} ${mm(t.diameterMm)}, ${mm(t.lengthMm)} long` : 'Nothing picked yet'}>
      <PointerHint text={t ? 'Click another hole or rod to thread that one instead.' : 'Click the wall of a round hole, or the side of a rod or boss.'} />
      {sizes.length ? (
        <Row label={<>Size <span className="tp-aside">pitch {sizes.find((s) => s.name === size)?.pitchMm ?? ''} mm</span></>} htmlFor="thread-size">
          <Select id="thread-size" size="sm" aria-label="Thread size" value={size} onChange={(ev) => setSize(ev.target.value)}>
            {sizes.map((s) => (
              <option key={s.name} value={s.name}>{s.name}</option>
            ))}
          </Select>
        </Row>
      ) : edit ? (
        <Note>{edit.params.label}. Click the hole or rod again to pick another size.</Note>
      ) : null}
      {t ? (
        <Num id="thread-length" label="Length" unit="mm" value={length} onChange={setLength} onEnter={() => void apply()} />
      ) : null}
      {sized ? (
        <Note testId="thread-words">
          {sized.words.map((w) => (
            <span key={w} className="tp-line">{w}</span>
          ))}
        </Note>
      ) : null}
      {note ? <Message text={note} /> : null}
      <ToolFooter verb="Cut thread" onApply={apply} busy={busy} disabled={!target || !(sized || edit)} repeat={!edit} />
    </Shell>
  )
}
