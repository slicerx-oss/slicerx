// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The Model tree, as Fusion's browser: the design's sketches (from the timeline), then its bodies, each object on the
// plate with its history steps under it (a sketch as a sub-row under its extrude), then its parts and volumes. The
// selected object, and one whose step is open, start expanded.
// Steps use the same rows and operations as the history list in Slice (cad/history), so nothing new is stored.
// It is a tree to the keyboard: one row is in the tab order, Up and Down move between rows, Right opens an object or
// goes into it (on a step, to its More button), Left closes it or goes back to its object, and Home and End jump.
import { Icon } from '@slicerx/ui'
import { inOwnTree, useContextMenu } from '@slicerx/ui/context-menu'
import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent } from 'react'
import type { SketchItem } from '@slicerx/cad-history'
import { HistorySteps } from '../../cad/history/history-panel'
import { SketchMenu } from '../../cad/sketch-menu'
import { openSketch, useSketchInUse } from '../../cad/sketches'
import { useSketchPicker } from '../../cad/sketch-pick'
import { selectObject } from '../../plate/edit'
import { MAX_NAME, onRenameRequest, renameObject } from '../../plate/object-list'
import { get, useApp, type PlateEntry } from '../../state/store'
import { ObjectMenu } from './context-menus'
import { filterTree, startsFilter } from './tree-filter'

const ROW = '[data-tree-row]'

/** The tree's rows in order. Rows inside a closed object are not drawn, so they are not here either. */
function rows(tree: HTMLElement): HTMLElement[] {
  return [...tree.querySelectorAll<HTMLElement>(ROW)].filter((el) => !(el as HTMLButtonElement).disabled)
}

/** Arrow keys on the tree. Exported for its test. */
export function treeKey(tree: HTMLElement, e: Pick<KeyboardEvent, 'key' | 'target' | 'preventDefault'>, toggle: (objectId: string, open: boolean) => void): void {
  const target = e.target as HTMLElement
  const list = rows(tree)
  const row = target.closest<HTMLElement>(ROW) ?? target.closest('.cad-step')?.querySelector<HTMLElement>(ROW) ?? null
  const i = row ? list.indexOf(row) : -1
  const obj = target.closest<HTMLElement>('.dtree-obj')
  const onObject = row?.classList.contains('dtree-name') ?? false
  const go = (el: HTMLElement | null | undefined) => {
    if (!el) return
    e.preventDefault()
    el.focus()
  }
  if (e.key === 'ArrowDown') go(list[i + 1])
  else if (e.key === 'ArrowUp') go(list[Math.max(0, i - 1)])
  else if (e.key === 'Home') go(list[0])
  else if (e.key === 'End') go(list[list.length - 1])
  else if (e.key === 'ArrowRight' && obj) {
    const id = obj.dataset['objectId']!
    if (onObject && obj.dataset['open'] === undefined) {
      e.preventDefault()
      toggle(id, true)
    } else if (onObject) go(list[i + 1])
    else if (target === row) go(target.closest('.cad-step')?.querySelector<HTMLElement>('.cad-step-more-btn'))
  } else if (e.key === 'ArrowLeft' && obj) {
    const id = obj.dataset['objectId']!
    if (row && target !== row) go(row)
    else if (onObject && obj.dataset['open'] !== undefined) {
      e.preventDefault()
      toggle(id, false)
    } else if (!onObject) go(obj.querySelector<HTMLElement>('.dtree-name'))
  }
}

export function HistoryTree() {
  const plate = useApp((s) => s.plate)
  // A step being edited rolls its object back; when the object did not exist yet it leaves the plate, so the tree keeps it.
  const editing = useApp((s) => s.historyEdit)
  const selection = useApp((s) => s.selection)
  const selected = useApp((s) => s.selectedIds)
  const timeline = useApp((s) => s.timeline)
  const [open, setOpen] = useState<Record<string, boolean>>({})
  // The filter: null while it is shut; typing in the tree opens it with that character.
  const [query, setQuery] = useState<string | null>(null)
  const ref = useRef<HTMLUListElement>(null)
  const objects: PlateEntry[] = editing && !plate.some((p) => p.id === editing.objectId) ? [...plate, editing.original] : plate
  const shown = filterTree(objects.map((p) => (editing?.objectId === p.id ? { ...p, history: editing.original.history } : p)), query ?? '')
  const visible = objects.filter((p) => shown.get(p.id)?.show !== false)
  // bodies with steps past the marker: the tree keeps those steps, dimmed
  const rolled = new Set(timeline.items.slice(timeline.marker).flatMap((it) => (it.kind === 'feature' ? [it.body] : [])))
  const closeFilter = () => {
    setQuery(null)
    requestAnimationFrame(() => ref.current?.querySelector<HTMLElement>('[data-tree-row][tabindex="0"]')?.focus())
  }

  // Roving focus: the focused row, or else the selected object, or else the first row, is the one Tab reaches.
  useLayoutEffect(() => {
    const tree = ref.current
    if (!tree) return
    const list = rows(tree)
    const current = list.find((el) => el === document.activeElement) ?? list.find((el) => el.getAttribute('aria-pressed') === 'true') ?? list[0]
    for (const el of tree.querySelectorAll<HTMLElement>(ROW)) el.tabIndex = el === current ? 0 : -1
  })

  const sketches = timeline.items.flatMap((k, i) => (k.kind === 'sketch' ? [{ k, later: i >= timeline.marker }] : []))
  const folder = (id: string, name: string, icon: 'sketch' | 'body', count: number) => {
    const isOpen = open[id] ?? true
    return (
      <div className="dtree-row">
        <button type="button" className="dtree-chev" tabIndex={-1} aria-hidden="true" onClick={() => setOpen((m) => ({ ...m, [id]: !isOpen }))}>
          <Icon name={isOpen ? 'chevron-down' : 'chevron-right'} size={14} />
        </button>
        <button type="button" className="dtree-folder-name" data-tree-row="" data-tip-title={name} data-tip-demo="still-model-tree" onClick={() => setOpen((m) => ({ ...m, [id]: !isOpen }))}>
          <Icon name={icon} size={16} />
          <span className="min0">{name}</span>
        </button>
        <span className="dtree-count sx-mono">{count}</span>
      </div>
    )
  }

  if (!objects.length && !sketches.length) return <p className="dtree-empty sx-small sx-muted">Add a model or a shape to start.</p>
  return (
    <>
    {query !== null ? (
      <div className="dtree-filter">
        <input
          className="sx-input"
          data-size="sm"
          data-testid="model-tree-filter"
          placeholder="Filter"
          aria-label="Filter the objects and steps"
          value={query}
          autoFocus
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Escape') {
              e.preventDefault()
              e.stopPropagation()
              closeFilter()
            } else if (e.key === 'ArrowDown') {
              e.preventDefault()
              ref.current?.querySelector<HTMLElement>('[data-tree-row]')?.focus()
            }
          }}
        />
        <span className="sx-small sx-muted sx-mono" aria-live="polite">{`${visible.length} of ${objects.length}`}</span>
      </div>
    ) : null}
    {query !== null && !visible.length ? <p className="dtree-empty sx-small sx-muted">{`Nothing matches "${query.trim()}"`}</p> : null}
    <ul
      ref={ref}
      className="dtree"
      role="tree"
      aria-label="Objects and their steps"
      data-typeahead=""
      onFocus={(e) => {
        const row = (e.target as HTMLElement).closest<HTMLElement>(ROW)
        if (row) for (const el of e.currentTarget.querySelectorAll<HTMLElement>(ROW)) el.tabIndex = el === row ? 0 : -1
      }}
      onKeyDown={(e) => {
        // A row's open menu is drawn outside the tree, but React sends its keys here too: they are the menu's own.
        if (!inOwnTree(e)) return
        // Typing in the tree filters it; the field opens with the first character.
        if (startsFilter(e) && !(e.target instanceof HTMLInputElement)) {
          e.preventDefault()
          setQuery((q) => (q ?? '') + e.key)
          return
        }
        if (e.key === 'Escape' && query !== null) {
          e.preventDefault()
          e.stopPropagation()
          return closeFilter()
        }
        // the arrows, Home and End in a step's number field move its caret
        if (e.target instanceof HTMLInputElement) return
        treeKey(e.currentTarget, e, (id, o) => setOpen((s) => ({ ...s, [id]: o })))
      }}
    >
      {sketches.length && query === null ? (
        <li className="dtree-folder" role="treeitem" aria-level={1} aria-expanded={open['folder:sketches'] ?? true} aria-label="Sketches" data-testid="model-tree-sketches">
          {folder('folder:sketches', 'Sketches', 'sketch', sketches.length)}
          {(open['folder:sketches'] ?? true) ? (
            <ul className="dtree-parts dtree-folder-list" role="group" aria-label="Sketches">
              {sketches.map(({ k, later }) => (
                <li key={k.id} role="treeitem" aria-level={2} aria-label={k.name}>
                  <SketchRow k={k} later={later} />
                </li>
              ))}
            </ul>
          ) : null}
        </li>
      ) : null}
      <li className="dtree-folder" role="treeitem" aria-level={1} aria-expanded={open['folder:bodies'] ?? true} aria-label="Bodies" data-testid="model-tree-bodies">
      {folder('folder:bodies', 'Bodies', 'body', visible.length)}
      {(open['folder:bodies'] ?? true) ? (
      <ul className="dtree dtree-folder-list" role="group" aria-label="Bodies">
      {visible.map((p) => {
        const steps = (editing?.objectId === p.id ? editing.original : p).history?.steps.length ?? 0
        const only = (shown.get(p.id) as { steps: ReadonlySet<number> | null } | undefined)?.steps ?? null
        const isOpen = only ? true : (open[p.id] ?? (p.id === selection || p.id === editing?.objectId))
        const isSel = p.id === selection || selected.includes(p.id)
        const kind = p.history ? 'body' : 'mesh'
        return (
          <li key={p.id} className="dtree-obj" role="treeitem" aria-level={2} aria-expanded={isOpen} aria-selected={isSel} aria-label={p.name} data-open={isOpen || undefined} data-object-id={p.id} data-testid="model-tree-object" data-kind={kind}>
            <ObjectRow entry={p} kind={kind} steps={steps} isOpen={isOpen} isSel={isSel} setOpen={(o) => setOpen((m) => ({ ...m, [p.id]: o }))} />
            {isOpen ? (
              <div className="dtree-body" role="group">
                {steps || rolled.has(p.id) ? <HistorySteps objectId={p.id} tree only={only} /> : null}
                <ul className="dtree-parts" role="group" aria-label={`Parts of ${p.name}`}>
                  {p.handle.parts.map((part, i) => (
                    <li key={`${part.name}-${i}`} role="treeitem" aria-level={3} aria-label={part.name}>
                      <button type="button" className="dtree-part" data-tree-row="" tabIndex={-1} onClick={() => selectObject(p.id, false)}>
                        <Icon name="part" size={16} />
                        <span className="min0">{part.name}</span>
                      </button>
                    </li>
                  ))}
                  {(p.volumes ?? []).map((v) => (
                    <li key={v.id} role="treeitem" aria-level={3} aria-label={v.name}>
                      <button type="button" className="dtree-part" data-tree-row="" tabIndex={-1} onClick={() => selectObject(p.id, false)}>
                        <Icon name="modifier" size={16} />
                        <span className="min0">{v.name}</span>
                      </button>
                    </li>
                  ))}
                </ul>
              </div>
            ) : null}
          </li>
        )
      })}
      </ul>
      ) : null}
      </li>
    </ul>
    </>
  )
}

/** An object's row: its name selects it, a double click or F2 renames it, and a right click, a long press or Shift+F10 opens its menu. */
function ObjectRow({ entry: p, kind, steps, isOpen, isSel, setOpen }: { entry: PlateEntry; kind: 'body' | 'mesh'; steps: number; isOpen: boolean; isSel: boolean; setOpen: (open: boolean) => void }) {
  const nameRef = useRef<HTMLButtonElement>(null)
  const [renaming, setRenaming] = useState(false)
  const hover = useApp((s) => s.hoverBody === p.id)
  useEffect(() => onRenameRequest(p.id, () => setRenaming(true)), [p.id])
  // The menu acts on the selection, so a right click on an object outside it selects that object first.
  const pick = () => {
    if (!get().selectedIds.includes(p.id)) selectObject(p.id, false)
  }
  const menu = useContextMenu()
  const open = (point: { x: number; y: number }) => {
    pick()
    if (nameRef.current) menu.show(nameRef.current, point)
  }
  return (
    <div
      className="dtree-row"
      data-selected={isSel || undefined}
      data-hover={hover || undefined}
      {...menu.bind}
      onContextMenu={(e) => {
        e.preventDefault()
        open({ x: e.clientX, y: e.clientY })
      }}
      onKeyDown={(e) => {
        if (renaming) return
        if (e.key === 'F2') {
          e.preventDefault()
          setRenaming(true)
        } else if (e.key === 'ContextMenu' || (e.key === 'F10' && e.shiftKey)) {
          e.preventDefault()
          const r = nameRef.current?.getBoundingClientRect()
          open({ x: (r?.left ?? 0) + 24, y: r?.bottom ?? 0 })
        }
      }}
    >
      <button type="button" className="dtree-chev" tabIndex={-1} aria-hidden="true" onClick={() => setOpen(!isOpen)}>
        <Icon name={isOpen ? 'chevron-down' : 'chevron-right'} size={14} />
      </button>
      {renaming ? (
        <NameField
          value={p.name}
          label={`Name of ${p.name}`}
          onDone={(name) => {
            setRenaming(false)
            if (name !== null && name.trim()) renameObject(p.id, name)
            requestAnimationFrame(() => nameRef.current?.focus())
          }}
        />
      ) : (
        <button
          ref={nameRef}
          type="button"
          className="dtree-name"
          data-tree-row=""
          aria-pressed={isSel}
          onClick={(e) => {
            const additive = e.metaKey || e.ctrlKey || e.shiftKey
            selectObject(p.id, additive)
            if (!additive) setOpen(true)
          }}
          onDoubleClick={(e) => {
            e.preventDefault()
            setRenaming(true)
          }}
        >
          <Icon name={kind === 'body' ? 'body' : 'mesh-object'} size={16} />
          <span className="min0">{p.name}</span>
          {p.locked ? <Icon name="lock" size={14} className="dtree-state" label="Locked" /> : null}
          {p.printable === false ? <Icon name="hide" size={14} className="dtree-state" label="Not printed" /> : null}
        </button>
      )}
      {steps ? <span className="dtree-count sx-mono" aria-label={steps === 1 ? '1 step' : `${steps} steps`}>{steps}</span> : null}
      <ObjectMenu at={menu.at} onClose={menu.close} entry={p} onRename={() => setRenaming(true)} />
    </div>
  )
}

/** The inline name field: Enter or leaving it saves, Escape keeps the old name. */
function NameField({ value, label, onDone }: { value: string; label: string; onDone: (name: string | null) => void }) {
  const [text, setText] = useState(value)
  const done = useRef(false)
  const finish = (t: string | null) => {
    if (done.current) return
    done.current = true
    onDone(t)
  }
  return (
    <input
      className="sx-input dtree-rename"
      data-size="sm"
      data-testid="model-tree-rename"
      aria-label={label}
      value={text}
      maxLength={MAX_NAME}
      autoFocus
      onFocus={(e) => e.currentTarget.select()}
      onChange={(e) => setText(e.target.value)}
      onBlur={() => finish(text)}
      onKeyDown={(e) => {
        e.stopPropagation()
        if (e.key === 'Enter') finish(text)
        else if (e.key === 'Escape') finish(null)
      }}
    />
  )
}

/** A finished sketch in the tree: double-click opens it, its menu extrudes or revolves it. */
function SketchRow({ k, later }: { k: SketchItem; later: boolean }) {
  const menu = useContextMenu()
  const loops = k.loops.length === 1 ? '1 loop' : `${k.loops.length} loops`
  // an Extrude or Revolve from its menu is using it
  const used = useSketchInUse() === k.id
  // Loft or Sweep is open: a click picks the sketch there, and a picked one shows its mark
  const picker = useSketchPicker()
  const mark = picker?.marks.get(k.id)
  return (
    <>
      <button
        type="button"
        className="dtree-part"
        data-tree-row=""
        tabIndex={-1}
        data-later={later || undefined}
        data-current={used || mark !== undefined || undefined}
        data-testid="model-tree-sketch"
        data-pick={mark}
        aria-haspopup="menu"
        aria-pressed={picker && !later ? mark !== undefined : undefined}
        data-tip-title={k.name}
        data-tip-body={later ? 'Rolled back: move the timeline marker past it to use it.' : picker ? (mark !== undefined ? 'Picked. Click again to take it off.' : `${loops}. Click to pick it.`) : `${loops}. Double-click to edit it, right-click to extrude or revolve it.`}
        {...menu.bind}
        onClick={() => {
          if (picker && !later) picker.pick(k.id)
        }}
        onDoubleClick={() => !later && !picker && openSketch({ id: k.id, mode: 'edit' })}
      >
        <Icon name="sketch" size={16} />
        <span className="min0">{k.name}</span>
        {mark !== undefined ? <span className="dtree-pick" aria-hidden="true">{mark}</span> : null}
      </button>
      <SketchMenu at={menu.at} onClose={menu.close} id={k.id} name={k.name} later={later} />
    </>
  )
}
