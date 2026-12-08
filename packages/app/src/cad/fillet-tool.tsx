// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Fillet and chamfer (docs/cad-fillet.md): round or bevel the straight edges where two flat faces
// meet. Hover lights the edge under the cursor, a click picks it, Shift and a click add more, and
// "Whole loop" takes every edge around the face. A typed radius or distance shows what would go (a ghost
// seen through the part) and what would be added (tinted) before the op runs once on Apply, as a step of the
// object's history. A size the engine refuses keeps the last good preview on screen, with the error in the panel.
//
// Speed: the view reports the cursor at most once a frame and only while this tool is open. The
// engine is asked about a face once (edge.pick gives the ring of edges around it); moving along that
// face picks the nearest edge of the ring here, with no engine call and no React render.
import type { EdgePreviewSpec, PickEvent, ProbeHover } from '@slicerx/viewport'
import { Button } from '@slicerx/ui'
import { useCallback, useEffect, useRef, useState } from 'react'
import type { Vec3 } from '../geom/cad'
import { edgePreview, pickEdge, type EdgePick, type EdgeRef } from './edge-api'
import { toGeom } from '../geom/client'
import { useHost } from '../host'
import { cameraBus } from '../plate/tools'
import { get, set, toast, useApp, type PlateEntry, type SubPick } from '../state/store'
import { addEdge, applyEdges, edgeDistance, edgeLines, edgeParams, fitsOf, pathLines, sameEdge, setLimit, withFits, type EdgeFit, type Kind } from './edges'
import { followed } from '@slicerx/cad-history'
import { editing, nowOf, saveStep } from './history/ops'
import { meshPartsOf } from './history/made-by'
import { editingNumber } from './history/step-number'
import { bindNext } from './history/record'
import { Choice, close, errorText, Message, Note, num, Num, PointerHint, Row, Shell, useProbe, ToolFooter } from './panel-kit'
import { follow, useDraft, useDraftObject, type Now } from './park'
import { filletKindHint } from './start-hint'
import { useLengthWords } from './use-units'
import { previewMessage, publishPreview, reportOf, toolError, useOpPreview } from './op-preview'

interface Picked {
  objectId: string
  partIndex: number
  edges: EdgeRef[]
  /** The last edge.pick, for its loop. */
  last: EdgePick | null
  /** What each picked edge was offered, for the most the whole set takes. */
  fits?: EdgeFit[]
}

const movedEdge = (e: EdgeRef, now: Now): EdgeRef => ({ a: now.point(e.a), b: now.point(e.b), face: now.dir(e.face), ...(e.center ? { center: now.point(e.center) } : {}), ...(e.keys ? { keys: e.keys } : {}) })

function editState(): { index: number; picked: Picked; kind: Kind; size: string; size2: string } | null {
  const ed = editing()
  const p = ed?.step.params
  if (!ed || !p || (p.op !== 'edge.fillet' && p.op !== 'edge.chamfer')) return null
  const now = nowOf(ed.step, ed.entry.transform)
  // Where the edges are now, after the faces they sit on moved.
  const q = followed(ed.step, ed.entry.history?.steps ?? []).params
  const edges = (q.op === 'edge.fillet' || q.op === 'edge.chamfer' ? q.edges : p.edges).map((e) => movedEdge(e, now))
  return {
    index: ed.index,
    picked: { objectId: ed.entry.id, partIndex: Math.max(0, ed.step.part), edges, last: null, fits: [] },
    kind: p.op === 'edge.fillet' ? 'fillet' : 'chamfer',
    size: String(p.op === 'edge.fillet' ? p.radiusMm : p.distanceMm),
    size2: p.op === 'edge.chamfer' && p.distance2Mm !== undefined ? String(p.distance2Mm) : '',
  }
}

/** A bending edge by its ends, for the drawing points kept for it. */
const pathKey = (e: EdgeRef): string => [...e.a, ...e.b].map((n) => n.toFixed(4)).join(',')

export function FilletTool() {
  const host = useHost()
  const view = cameraBus()?.cad
  const words = useLengthWords()
  const [edit] = useState(editState)
  const [kind, setKind] = useDraft<Kind>('kind', () => edit?.kind ?? filletKindHint() ?? 'fillet')
  const [picked, setPicked] = useDraft<Picked | null>('picked', edit?.picked ?? null, follow((p, now) => p && { ...p, edges: p.edges.map((e) => movedEdge(e, now)), last: null, fits: [] }))
  useDraftObject(picked?.objectId)
  const [size, setSize] = useDraft('size', edit?.size ?? '1')
  const [size2, setSize2] = useDraft('size2', edit?.size2 ?? '')
  const [note, setNote] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  // What the view draws: the newest good preview, kept through a size the engine refuses.
  const [prev, step] = useOpPreview<EdgePreviewSpec>()
  // The hover path reads and writes here, outside React.
  const live = useRef({ picked, hover: null as EdgeRef | null, ring: null as { objectId: string; partIndex: number; point: Vec3; normal: Vec3; edges: EdgeRef[] } | null, asking: null as AbortController | null })
  live.current.picked = picked

  const entryOf = (id: string): PlateEntry | undefined => get().plate.find((p) => p.id === id)
  // The points of each bending edge the engine has named, to draw it along its curve rather than end to end.
  const paths = useRef(new Map<string, Vec3[]>())
  const linesOf = useCallback((e: EdgeRef) => {
    const path = e.curved ? paths.current.get(pathKey(e)) : undefined
    return path ? pathLines(path) : edgeLines(e)
  }, [])

  // Guides: picked edges as lines (a round edge as its circle), the hovered one with its end points.
  const draw = useCallback(() => {
    const l = live.current
    const lines = (l.picked?.edges ?? []).flatMap(linesOf)
    const h = l.hover
    if (h && !l.picked?.edges.some((e) => sameEdge(e, h))) lines.push(...linesOf(h))
    cameraBus()?.guides?.({ lines, points: h ? [h.a, h.b] : [] })
  }, [linesOf])
  useEffect(draw, [picked, draw])

  const ask = useCallback(async (objectId: string, partIndex: number, triangle: number, at: Vec3, signal?: AbortSignal): Promise<EdgePick> => {
    const e = entryOf(objectId)
    const part = e?.parts[partIndex]
    if (!e || !part) throw new Error('That object is gone.')
    // a part its exact replay built as a solid: its curved edges are picked too
    const exact = e.history?.exact === true && !((await meshPartsOf(e)) ?? []).includes(partIndex)
    const p = await pickEdge({ mesh: toGeom(part), transform: e.transform }, { triangle, at }, signal, exact)
    if (p.path) paths.current.set(pathKey(p.edge), p.path)
    return p
  }, [])

  // Hover: once per face from the engine, then the nearest edge of that face's ring, here.
  useEffect(() => {
    if (!view) return
    view.setProbeHover(true)
    const off = view.on('probehover', (h: ProbeHover | null) => {
      const l = live.current
      if (!h) {
        if (l.hover) {
          l.hover = null
          draw()
        }
        return
      }
      const r = l.ring
      if (r && r.objectId === h.objectId && r.partIndex === h.partIndex && Math.abs((h.point[0] - r.point[0]) * r.normal[0] + (h.point[1] - r.point[1]) * r.normal[1] + (h.point[2] - r.point[2]) * r.normal[2]) < 0.01) {
        let best: EdgeRef | null = null
        let bestD = Infinity
        for (const e of r.edges) {
          const d = edgeDistance(h.point, e)
          if (d < bestD) {
            bestD = d
            best = e
          }
        }
        if (best !== l.hover) {
          l.hover = best
          draw()
        }
        return
      }
      if (l.asking) return
      const ac = new AbortController()
      l.asking = ac
      ask(h.objectId, h.partIndex, h.triangle, h.point, ac.signal).then(
        (p) => {
          l.ring = { objectId: h.objectId, partIndex: h.partIndex, point: h.point, normal: p.faces[0]?.normal ?? [0, 0, 1], edges: p.loop.length ? p.loop.map((x) => x.edge) : [p.edge] }
          l.hover = p.edge
          draw()
        },
        () => {
          // A curved face or a pick far from any edge: nothing to light.
          l.ring = null
          if (l.hover) {
            l.hover = null
            draw()
          }
        },
      ).finally(() => {
        if (l.asking === ac) l.asking = null
      })
    })
    return () => {
      off()
      live.current.asking?.abort()
      view.setProbeHover(false)
    }
  }, [view, ask, draw])

  // Where each picked edge was clicked, so Model's pick can name it (the pill) and hand it back when a tool opens again.
  const hits = useRef<{ edge: EdgeRef; triangle: number; point: Vec3 }[]>([])
  const onPick = useCallback(
    (hit: PickEvent) => {
      // A click on an outline edge, or just past it, misses the model: the view's nearest hit finds the edge there.
      const at = hit.objectId && hit.triangle !== null && hit.point ? { objectId: hit.objectId, partIndex: hit.partIndex ?? 0, triangle: hit.triangle, point: hit.point } : hit.near
      if (!at || at.triangle < 0) return
      const { objectId, partIndex, triangle, point } = at
      setNote(null)
      void ask(objectId, partIndex, triangle, point).then(
        (p) => {
          if (!p.supported) return setNote(p.reason ?? 'This edge cannot be rounded or beveled.')
          hits.current = [...hits.current.filter((h) => !sameEdge(h.edge, p.edge)), { edge: p.edge, triangle, point }]
          const cur = live.current.picked
          const same = cur && cur.objectId === objectId && cur.partIndex === partIndex
          setPicked({ objectId, partIndex, edges: addEdge(same ? cur.edges : [], p.edge, Boolean(hit.shift) && Boolean(same)), last: p, fits: withFits(same ? (cur.fits ?? []) : [], fitsOf(p, false)) })
        },
        (e: unknown) => setNote(errorText(e)),
      )
    },
    [ask],
  )
  useProbe(onPick, false)

  // The pill says what the tool works on: the picked edges show as Model's edge picks while the tool has them, and stay
  // picked when the tool closes. Clearing the pick (the pill's clear) drops the tool's edges too.
  const mirrored = useRef<SubPick[] | null>(null)
  useEffect(() => {
    if (picked && picked.edges.length) {
      const subs: SubPick[] = picked.edges.map((e) => {
        const h = hits.current.find((x) => sameEdge(x.edge, e))
        const mid: Vec3 = [(e.a[0] + e.b[0]) / 2, (e.a[1] + e.b[1]) / 2, (e.a[2] + e.b[2]) / 2]
        const lines = linesOf(e)
        return { kind: 'edge', objectId: picked.objectId, partIndex: picked.partIndex, triangle: h?.triangle ?? -1, point: h?.point ?? mid, lines, ...(lines.length > 1 ? { round: true } : {}) }
      })
      mirrored.current = subs
      set({ subPicks: subs, selection: picked.objectId, selectedIds: [picked.objectId], towerSelected: false })
    } else if (mirrored.current) {
      const was = mirrored.current
      mirrored.current = null
      set((s) => ({ subPicks: s.subPicks.filter((x) => !was.includes(x)) }))
    }
  }, [picked, linesOf])
  const picksGone = useApp((s) => mirrored.current !== null && !mirrored.current.some((p) => s.subPicks.includes(p)))
  useEffect(() => {
    if (!picksGone || busy) return
    mirrored.current = null
    setPicked(null)
  }, [picksGone, busy, setPicked])

  const wholeLoop = () => {
    const p = picked?.last
    if (!picked || !p) return
    const more = p.loop.filter((x) => x.supported).map((x) => x.edge)
    const skipped = p.loop.length - more.length
    setPicked({ ...picked, edges: more.reduce((acc, e) => (acc.some((x) => sameEdge(x, e)) ? acc : [...acc, e]), picked.edges), fits: withFits(picked.fits ?? [], fitsOf(p, true)) })
    if (skipped) setNote(`${skipped} ${skipped === 1 ? 'edge' : 'edges'} of the loop cannot be rounded and stay as they are.`)
  }

  const s1 = num(size)
  const s2 = size2.trim() === '' ? null : num(size2)
  const sizeOk = Number.isFinite(s1) && s1 > 0 && (s2 === null || (Number.isFinite(s2) && s2 > 0))
  // the most every picked edge takes together, not just the last one picked
  const limit = picked ? setLimit(kind, picked.edges, picked.fits ?? []) : null

  // The live preview, a moment after the last change. A newer change cancels the one running; a size that does not
  // read or that the engine refuses keeps the last good preview, with the error.
  useEffect(() => {
    if (!picked || !picked.edges.length) return void step({ type: 'clear' })
    if (!sizeOk) return void step({ type: 'fail', message: kind === 'fillet' ? 'Type a radius above 0 mm.' : 'Type a distance above 0 mm.' })
    // the mesh cannot preview a round on a bending edge; the exact solid makes it on apply
    if (picked.edges.some((x) => x.curved)) return void step({ type: 'clear' })
    const e = entryOf(picked.objectId)
    const part = e?.parts[picked.partIndex]
    if (!e || !part) return
    step({ type: 'request' })
    const ac = new AbortController()
    const t = setTimeout(() => {
      edgePreview({ mesh: { mesh: toGeom(part), transform: e.transform }, edges: picked.edges, profile: kind === 'fillet' ? { kind, radiusMm: s1 } : { kind, distanceMm: s1, ...(s2 !== null ? { distance2Mm: s2 } : {}) } }, ac.signal).then(
        (r) => !ac.signal.aborted && step({ type: 'ok', value: r }),
        (err: unknown) => !ac.signal.aborted && step({ type: 'fail', message: toolError(err, { radiusMm: s1, distanceMm: s1, distance2Mm: s2 }) }),
      )
    }, 120)
    return () => {
      clearTimeout(t)
      ac.abort()
    }
  }, [picked, kind, s1, s2, sizeOk])
  useEffect(() => view?.setEdgePreview(prev.shown), [view, prev.shown])
  useEffect(() => () => view?.setEdgePreview(null), [view])
  useEffect(() => {
    const shown = prev.shown
    publishPreview(reportOf(kind, prev, { adds: !!shown?.join && shown.join.indices.length >= 3, removes: !!shown?.cut && shown.cut.indices.length >= 3 }))
  }, [prev, kind])
  useEffect(() => () => publishPreview(null), [])

  // Round and Bevel, and Enter in a size field, run on the same rule: edges picked, sizes that read, and no preview error.
  const canRound = !!picked?.edges.length && sizeOk && prev.status !== 'error'
  const apply = async () => {
    if (!picked || !canRound || busy) return
    setBusy(true)
    setNote(null)
    try {
      const params = edgeParams(kind, picked.edges, s1, kind === 'chamfer' ? s2 : null)
      bindNext(size)
      if (edit) {
        const said = await saveStep(host.slicer, params)
        toast(said.message, said.warn ? 'warn' : 'ok')
        set({ objectTool: null })
        return
      }
      const r = await applyEdges(host.slicer, picked.objectId, picked.partIndex, params)
      toast(r.message, r.warn ? 'warn' : 'ok')
      // The edges moved: the next ones are picked on the new mesh.
      setPicked(null)
      live.current.ring = null
      return true
    } catch (err) {
      setNote(toolError(err, { radiusMm: s1, distanceMm: s1, distance2Mm: s2 }))
    } finally {
      setBusy(false)
    }
  }

  const n = picked?.edges.length ?? 0
  const previewWords = previewMessage(prev)
  return (
    <Shell title="Fillet and chamfer" aside={edit ? `Editing step ${editingNumber(edit.index)}` : n ? `${n} ${n === 1 ? 'edge' : 'edges'}` : 'No edge yet'}>
      <PointerHint text={n ? 'Shift and click to add or remove an edge.' : 'Click an edge between two flat faces. Shift and click adds more.'} />
      <Choice id="edge-kind" label="Edge shape" bare value={kind} onChange={setKind} options={[{ value: 'fillet', label: 'Fillet' }, { value: 'chamfer', label: 'Chamfer' }]} />
      <Num id="edge-size" label={kind === 'fillet' ? 'Radius' : 'Distance'} unit="mm" value={size} onChange={setSize} onEnter={() => void apply()} />
      {kind === 'chamfer' ? <Num id="edge-size2" label="Other face, if different" unit="mm" value={size2} onChange={setSize2} onEnter={() => void apply()} /> : null}
      {limit !== null && Number.isFinite(limit) ? <Note>At most {words(limit)} on the picked {n === 1 ? 'edge' : 'edges'}.</Note> : null}
      <Row label={picked?.last ? `${picked.last.loop.length} edges around this face` : 'Pick an edge to offer its loop'}>
        <Button size="sm" className="tp-pill" data-tip="cad.edgeLoop" disabled={!picked?.last || busy} onClick={wholeLoop}>Whole loop</Button>
      </Row>
      {previewWords ? <Message text={previewWords} tone="error" testId="op-preview-error" /> : null}
      {note ? <Message text={note} /> : null}
      <ToolFooter verb={kind === 'fillet' ? 'Round' : 'Bevel'} verbs={['Round', 'Bevel']} onApply={apply} busy={busy} disabled={!canRound} repeat={!edit} />
    </Shell>
  )
}
