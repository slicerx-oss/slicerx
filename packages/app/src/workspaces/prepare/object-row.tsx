// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// One object in the Objects card: a 36 px row with its thumbnail, name, part colors, a badge for settings of its own,
// one warning icon, lock and print toggles that show on hover (and stay while on), and a chevron that opens the tree
// of its parts and volumes. A click selects it, Cmd or Ctrl adds it, a double-click or F2 renames it in place.
import { Button, Icon, Menu, MenuItem, MenuSeparator, SwatchRing, tipAttrs, type IconName } from '@slicerx/ui'
import { useContextMenu } from '@slicerx/ui/context-menu'
import { lazy, memo, Suspense, useEffect, useRef, useState, type KeyboardEvent } from 'react'
import { MAX_PART_NAME } from '@slicerx/cad-history'
import { partBadge, slotLabel } from '../../filament/rail'
import { effectiveSlot, type ResolvedSlot } from '../../filament/slots'
import { useResolvedSlots, useStripSlots } from '../../filament/use-slots'
import { mixSwatch, type MixedFilament } from '../../filament/mixes'
import { effectiveMode, useLayout } from '../../first-run/look'
import { partCount, triangles } from '../../lib/estimate-line'
import { usePhoneLayout } from '../../lib/phone-layout'
import { MiddleName } from '../../lib/short-name'
import { Silhouette } from '../../parts'
import { selectObject } from '../../plate/edit'
import { clonePart, movePart, renamePart } from '../../plate/parts'
import { useHost } from '../../host'
import { moveObject, onRenameRequest, plateWarnings, renameObject, setPartSlot, toggleLock, togglePrintable, type ObjectMatch, type ObjectWarning } from '../../plate/object-list'
import { countSettings } from '../../plate/easy-groups'
import { removeVolume, ROLE_LABEL } from '../../plate/volumes'
import { get, selectedIds, set, toast, useApp, type PlateEntry, type VolumeRole } from '../../state/store'
import { SelectionMenu } from './selection-bar'
import { ObjectNozzleChip } from './object-nozzle'
import { useSimpleGroups } from './simple-groups'

const FitNotes = lazy(() => import('./fit-notes').then((m) => ({ default: m.FitNotes })))

const DRAG_TYPE = 'text/x-sx-object'
/** A part dragged inside its object's tree: `<object id> <part index>`. */
const PART_DRAG_TYPE = 'text/x-sx-part'

/** Runs a part edit and says what went wrong, if anything. */
function partEdit(fn: () => Promise<unknown>): void {
  void fn().catch((e: unknown) => toast(e instanceof Error ? e.message : String(e), 'error'))
}

/** The icon for each volume role in the tree, instead of a colored dot. */
export const ROLE_ICON: Record<VolumeRole, IconName> = { negative: 'negative-part', support_blocker: 'support-blocker', support_enforcer: 'support-enforcer', modifier: 'modifier' }

/** How many settings an object has of its own, its parts' included; keys one Simple control writes count once. */
export function overrideCount(objectSettings: Readonly<Record<string, unknown>> | undefined, partSettings: PlateEntry['partSettings'], groups: readonly (readonly string[])[] = []): number {
  return countSettings(Object.keys(objectSettings ?? {}), groups) + Object.values(partSettings ?? {}).reduce((n, s) => n + countSettings(Object.keys(s), groups), 0)
}

/** "2 settings differ from the plate". */
export function overrideText(n: number): string {
  return `${n} ${n === 1 ? 'setting differs' : 'settings differ'} from the plate`
}

/** The filament badge of a part: its swatch and its slot in full, or "?" with a warning when the filament is not one of the project's. */
function PartSlotBadge({ part, slot, slots, strip, fallback, mixes, onOpen }: { part: { name: string }; slot: number; slots: readonly ResolvedSlot[]; strip: readonly ResolvedSlot[]; fallback: string | undefined; mixes: readonly MixedFilament[]; onOpen: (at: { x: number; y: number }) => void }) {
  const mix = mixes.find((m) => m.id === slot)
  if (mix) {
    const sw = mixSwatch(mix, slots.map((r) => r.color))
    return (
      <button
        type="button"
        className="part-slot"
        data-testid="object-part-slot"
        data-slot={slot}
        data-mix="true"
        aria-haspopup="menu"
        aria-label={`Filament for ${part.name}: mix ${mix.name}`}
        {...tipAttrs({ title: `Filament for ${part.name}`, body: `Mix ${mix.name}, ${mix.ratio[0]}:${mix.ratio[1]}` })}
        onClick={(e) => {
          const r = e.currentTarget.getBoundingClientRect()
          onOpen({ x: r.left, y: r.bottom + 4 })
        }}
      >
        <span className="part-slot-n">M</span>
        <SwatchRing color={sw.color} size={20} mix={{ a: sw.a, b: sw.b, ratio: mix.ratio }} />
      </button>
    )
  }
  const badge = partBadge(slot, strip)
  const s = badge.known ? slots[slot - 1] : undefined
  const warning = `No filament is assigned to ${part.name}. Pick one.`
  return (
    <button
      type="button"
      className="part-slot"
      data-testid="object-part-slot"
      data-slot={slot}
      data-unassigned={badge.known ? undefined : 'true'}
      aria-haspopup="menu"
      aria-label={s ? `Filament for ${part.name}: ${slotLabel(s)}` : warning}
      {...tipAttrs({ title: badge.known ? `Filament for ${part.name}` : 'No filament', body: s ? slotLabel(s) : warning })}
      onClick={(e) => {
        const r = e.currentTarget.getBoundingClientRect()
        onOpen({ x: r.left, y: r.bottom + 4 })
      }}
    >
      {badge.known ? null : <Icon name="alert" size={12} className="part-slot-warn" />}
      <span className="part-slot-n">{badge.text}</span>
      <SwatchRing color={s?.color ?? (badge.known ? (fallback ?? 'var(--dim)') : 'none')} size={20} />
    </button>
  )
}

/** Part colors on the row: up to four, then "+2". */
export function rowSwatches(colors: readonly string[]): { shown: string[]; more: number } {
  return colors.length <= 4 ? { shown: [...colors], more: 0 } : { shown: colors.slice(0, 3), more: colors.length - 3 }
}

interface ObjectRowProps {
  entry: PlateEntry
  index: number
  count: number
  instanceOf: string | undefined
  match: ObjectMatch
  searching: boolean
}

const NO_WARNINGS: ObjectWarning[] = []

const sameList = <T,>(a: readonly T[], b: readonly T[]): boolean => a.length === b.length && a.every((v, i) => v === b[i])

/** A search makes a new match for every object, so a match counts as the same when it shows the same. */
function sameRow(a: ObjectRowProps, b: ObjectRowProps): boolean {
  return a.entry === b.entry && a.index === b.index && a.count === b.count && a.instanceOf === b.instanceOf && a.searching === b.searching && a.match.self === b.match.self && sameList(a.match.parts, b.match.parts) && sameList(a.match.volumes, b.match.volumes)
}

/** Kept while its own object, place and match are the same, so an edit of one object draws one row, not the list. */
export const ObjectRow = memo(function ObjectRow({ entry: p, index, count, instanceOf, match, searching }: ObjectRowProps) {
  const selected = useApp((s) => selectedIds(s).includes(p.id))
  const own = useApp((s) => s.objectSettings[p.id])
  const developer = effectiveMode(useApp((s) => s.settingsMode), useLayout()) === 'developer'
  const slots = useResolvedSlots()
  const strip = useStripSlots()
  const mixes = useApp((s) => s.mixes)
  // a phone shows the row and its print toggle; renaming, locking, parts and reordering wait for the desktop
  const phone = usePhoneLayout()
  const [open, setOpen] = useState(false)
  const [renaming, setRenaming] = useState(false)
  useEffect(() => (phone ? undefined : onRenameRequest(p.id, () => setRenaming(true))), [p.id, phone])
  const [drop, setDrop] = useState(false)
  const [slotMenu, setSlotMenu] = useState<{ part: string; at: { x: number; y: number } } | null>(null)
  const [partMenu, setPartMenu] = useState<{ index: number; at: { x: number; y: number } } | null>(null)
  // the part whose name is being typed in place, and whether Escape let it go (its blur then keeps the old name)
  const [renamingPart, setRenamingPart] = useState<number | null>(null)
  const partRenameLeft = useRef(false)
  const [partDrop, setPartDrop] = useState<number | null>(null)
  // the part being dragged in this tree, so the drop line shows on the side it lands on
  const dragging = useRef<number | null>(null)
  const host = useHost()
  const parts = p.handle.parts.length
  const warnings = useApp((s) => plateWarnings(s).get(p.id) ?? NO_WARNINGS)
  const groups = useSimpleGroups()
  const overrides = overrideCount(own, p.partSettings, groups)
  const colors = p.handle.parts.map((part, i) => {
    const mix = mixes.find((m) => m.id === effectiveSlot(p, part))
    return mix ? mixSwatch(mix, slots.map((r) => r.color)).color : (slots[effectiveSlot(p, part) - 1]?.color ?? p.colors[i] ?? 'var(--dim)')
  })
  const sw = rowSwatches(colors)
  // A search that finds a part or a volume opens the tree to show it.
  const treeOpen = !phone && (open || (searching && !match.self))
  const commit = (value: string) => {
    renameObject(p.id, value)
    setRenaming(false)
  }
  const onKey = (e: KeyboardEvent<HTMLButtonElement>) => {
    if (e.key === 'F2') {
      e.preventDefault()
      setRenaming(true)
    }
  }
  const slotCount = Math.max(4, slots.length)
  const scopePart = useApp((s) => s.scopePart)
  // A right click, a long press or Shift+F10 on a row outside the selection selects it first, as Finder does.
  const ctx = useContextMenu(() => {
    if (!selectedIds(get()).includes(p.id)) selectObject(p.id, 'set')
  })
  const order = `Position ${index + 1} of ${count}. Drag a row to reorder.`

  return (
    <li
      data-testid="object-row"
      data-object-id={p.id}
      className={`${selected ? 'obj sel' : 'obj'}${p.printable === false ? ' off' : ''}${drop ? ' drop' : ''}`}
      draggable={!renaming && !phone}
      onDragStart={(e) => {
        e.dataTransfer.setData(DRAG_TYPE, p.id)
        e.dataTransfer.effectAllowed = 'move'
      }}
      onDragEnd={() => setDrop(false)}
      onDragOver={(e) => {
        if (!e.dataTransfer.types.includes(DRAG_TYPE)) return
        e.preventDefault()
        setDrop(true)
      }}
      onDragLeave={() => setDrop(false)}
      onDrop={(e) => {
        e.preventDefault()
        setDrop(false)
        const id = e.dataTransfer.getData(DRAG_TYPE)
        if (id) moveObject(id, index)
      }}
    >
      <div className="obj-row" data-pinned={p.locked || p.printable === false ? true : undefined} {...(renaming || phone ? {} : ctx.bind)}>
        {renaming ? (
          <span className="obj-h obj-renaming">
            <span className="obj-thumb">{p.thumb ? <img src={p.thumb} alt="" /> : p.parts.length ? <Silhouette parts={p.parts} /> : null}</span>
            <input
              className="sx-input obj-rename-input"
              data-testid="object-rename"
              aria-label={`Name of ${p.name}`}
              defaultValue={p.name}
              maxLength={100}
              autoFocus
              onFocus={(e) => e.currentTarget.select()}
              onBlur={(e) => commit(e.currentTarget.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter') e.currentTarget.blur()
                if (e.key === 'Escape') {
                  e.preventDefault()
                  setRenaming(false)
                }
              }}
            />
          </span>
        ) : (
          <button
            type="button"
            className="obj-h"
            data-testid="object-select"
            aria-pressed={selected}
            {...tipAttrs({ title: p.name, body: `${instanceOf ? `Instance of ${instanceOf}` : partCount(p.handle.parts.length)}, ${triangles(p.handle.triangles)}. Double-click or F2 to rename.` })}
            onClick={(e) => selectObject(p.id, e.shiftKey ? 'range' : e.metaKey || e.ctrlKey ? 'toggle' : 'set')}
            onDoubleClick={phone ? undefined : () => setRenaming(true)}
            onKeyDown={onKey}
          >
            <span className="obj-thumb">{p.thumb ? <img src={p.thumb} alt="" /> : p.parts.length ? <Silhouette parts={p.parts} /> : null}</span>
            <span className="obj-text">
              <span className="obj-name" data-testid="object-name" {...tipAttrs({ title: p.name })}>
                <MiddleName name={p.name} />
              </span>
              <span className="obj-meta" {...tipAttrs({ title: triangles(p.handle.triangles) })}>
                {instanceOf ? `Instance of ${instanceOf}` : partCount(p.handle.parts.length)}
                {developer ? `, ${triangles(p.handle.triangles)}` : null}
              </span>
            </span>
            <span className="obj-swatches" aria-hidden="true">
              {sw.shown.map((c, i) => (
                <i key={i} style={{ background: c }} />
              ))}
              {sw.more ? <b>+{sw.more}</b> : null}
            </span>
          </button>
        )}
        <ObjectNozzleChip entry={p} />
        {overrides > 0 ? (
          <span className="obj-badge" data-testid="slice-object-override-badge" tabIndex={0} {...tipAttrs({ title: overrideText(overrides) })} aria-label={overrideText(overrides)}>
            <i aria-hidden="true" />
            {overrides}
          </span>
        ) : null}
        {warnings.length ? (
          <span className="obj-warn-ic" data-testid="object-warning" data-kind={warnings[0]!.kind} tabIndex={0} {...tipAttrs({ title: warnings.length === 1 ? warnings[0]!.text : `${warnings.length} warnings`, body: warnings.map((w) => w.text).join('. ') })} aria-label={warnings.map((w) => w.text).join('. ')}>
            <Icon name="alert" size={14} />
          </span>
        ) : null}
        <span className="obj-cluster">
          {phone ? null : <Button size="sm" variant="ghost" icon={p.locked ? 'lock' : 'unlock'} data-testid="object-lock" aria-label={`${p.locked ? 'Unlock' : 'Lock'} ${p.name}`} tip={{ title: p.locked ? 'Locked' : 'Lock', body: p.locked ? 'Click to let it move again.' : 'Keep it from moving, scaling or arranging.' }} pressed={Boolean(p.locked)} onClick={() => toggleLock([p.id])} />}
          <Button size="sm" variant="ghost" icon={p.printable === false ? 'hide' : 'show'} data-testid="object-printable" aria-label={`${p.printable === false ? 'Print' : 'Do not print'} ${p.name}`} tip={{ title: p.printable === false ? 'Not printed' : 'Printed', body: p.printable === false ? 'Click to print it again.' : 'Click to leave it out of the print.', key: 'V' }} pressed={p.printable === false} onClick={() => togglePrintable([p.id])} />
        </span>
        {phone ? null : <Button size="sm" variant="ghost" icon="chevron-down" className="obj-chev" data-testid="slice-object-expand" aria-expanded={treeOpen} aria-label={`${treeOpen ? 'Hide' : 'Show'} the parts of ${p.name}`} tip={{ title: treeOpen ? 'Hide parts' : 'Parts', body: 'Its parts and volumes, and a filament for each part.' }} onClick={() => setOpen(!treeOpen)} />}
      </div>
      <Suspense fallback={null}>
        <FitNotes id={p.id} />
      </Suspense>
      {treeOpen ? (
        <div className="obj-tree">
          <ul className="parts" aria-label={`Parts of ${p.name}`}>
            {p.handle.parts.map((part, i) =>
              !match.parts.includes(i) ? null : (
                <li
                  key={`${part.name}-${i}`}
                  className="part"
                  data-testid="object-part-row"
                  data-part-index={i}
                  data-drop={partDrop === i && dragging.current !== null && dragging.current !== i ? (dragging.current > i ? 'above' : 'below') : undefined}
                  draggable={parts > 1 && renamingPart !== i}
                  onDragStart={(e) => {
                    e.stopPropagation()
                    e.dataTransfer.setData(PART_DRAG_TYPE, `${p.id} ${i}`)
                    e.dataTransfer.effectAllowed = 'move'
                    dragging.current = i
                  }}
                  onDragEnd={() => {
                    dragging.current = null
                    setPartDrop(null)
                  }}
                  onDragOver={(e) => {
                    if (!e.dataTransfer.types.includes(PART_DRAG_TYPE)) return
                    e.preventDefault()
                    e.stopPropagation()
                    setPartDrop(i)
                  }}
                  onDragLeave={() => setPartDrop(null)}
                  onDrop={(e) => {
                    const [id, from] = e.dataTransfer.getData(PART_DRAG_TYPE).split(' ')
                    setPartDrop(null)
                    if (id !== p.id || from === undefined) return
                    e.preventDefault()
                    e.stopPropagation()
                    partEdit(() => movePart(host.slicer, p.id, Number(from), i))
                  }}
                >
                  <Icon name="part" size={14} className="part-role" />
                  {renamingPart === i ? (
                    <input
                      className="sx-input obj-rename-input part-rename-input"
                      data-testid="object-part-rename"
                      aria-label={`Name of ${part.name}`}
                      defaultValue={part.name}
                      maxLength={MAX_PART_NAME}
                      autoFocus
                      onFocus={(e) => {
                        partRenameLeft.current = false
                        e.currentTarget.select()
                      }}
                      onBlur={(e) => {
                        const value = e.currentTarget.value
                        setRenamingPart(null)
                        if (!partRenameLeft.current) partEdit(() => renamePart(host.slicer, p.id, i, value))
                      }}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter') e.currentTarget.blur()
                        if (e.key === 'Escape') {
                          e.preventDefault()
                          e.stopPropagation()
                          partRenameLeft.current = true
                          setRenamingPart(null)
                        }
                      }}
                    />
                  ) : (
                    <button
                      type="button"
                      className="n part-pick"
                      data-testid="slice-object-part"
                      aria-pressed={scopePart?.id === p.id && scopePart.part === part.name}
                      aria-keyshortcuts="Alt+ArrowUp Alt+ArrowDown F2"
                      {...tipAttrs({ title: part.name, body: `Pick this part to give it settings of its own. Part ${i + 1} of ${parts}: drag it, or press Alt and an arrow key, to reorder. Double-click or F2 to rename.` })}
                      onClick={() => set({ selection: p.id, selectedIds: [p.id], scopePart: { id: p.id, part: part.name }, settingsScope: 'objects' })}
                      onDoubleClick={() => setRenamingPart(i)}
                      onKeyDown={(e) => {
                        if (e.key === 'F2') {
                          e.preventDefault()
                          setRenamingPart(i)
                          return
                        }
                        if (!e.altKey || (e.key !== 'ArrowUp' && e.key !== 'ArrowDown')) return
                        e.preventDefault()
                        const to = e.key === 'ArrowUp' ? i - 1 : i + 1
                        if (to >= 0 && to < parts) partEdit(() => movePart(host.slicer, p.id, i, to))
                      }}
                    >
                      {part.name}
                    </button>
                  )}
                  <PartSlotBadge part={part} slot={effectiveSlot(p, part)} slots={slots} strip={strip} fallback={p.colors[i]} mixes={mixes} onOpen={(at) => setSlotMenu({ part: part.name, at })} />
                  <Button
                    size="sm"
                    variant="ghost"
                    icon="more"
                    className="part-more"
                    data-testid="object-part-more"
                    aria-haspopup="menu"
                    aria-label={`More for ${part.name}`}
                    tip={{ title: 'Part', body: 'Rename it, clone it, or move it up or down the list.' }}
                    onClick={(e) => {
                      const r = e.currentTarget.getBoundingClientRect()
                      setPartMenu({ index: i, at: { x: r.left, y: r.bottom + 4 } })
                    }}
                  />
                </li>
              ),
            )}
            {(p.volumes ?? []).map((v) =>
              !match.volumes.includes(v.id) ? null : (
                <li key={v.id} className="part vol" data-testid="slice-object-volume" data-role={v.role}>
                  <Icon name={ROLE_ICON[v.role]} size={14} className="part-role" />
                  <span className="n">{v.name}</span>
                  <span className="sx-small sx-dim">{ROLE_LABEL[v.role]}</span>
                  <Button size="sm" variant="ghost" icon="delete" aria-label={`Remove ${v.name} from ${p.name}`} onClick={() => removeVolume(p.id, v.id)} />
                </li>
              ),
            )}
          </ul>
          <div className="obj-order">
            <Button size="sm" variant="ghost" icon="arrow-up" aria-label={`Move ${p.name} up`} disabled={index === 0} onClick={() => moveObject(p.id, index - 1)} tip={{ title: 'Move up', body: order }} />
            <Button size="sm" variant="ghost" icon="arrow-down" aria-label={`Move ${p.name} down`} disabled={index === count - 1} onClick={() => moveObject(p.id, index + 1)} tip={{ title: 'Move down', body: order }} />
          </div>
        </div>
      ) : null}
      {phone || !ctx.at ? null : <SelectionMenu at={ctx.at} onClose={ctx.close} label={p.name} />}
      <Menu open={partMenu !== null} onClose={() => setPartMenu(null)} label="Part" at={partMenu?.at} testId="object-part-menu">
        <MenuItem
          icon="rename"
          aside="F2"
          data-testid="object-part-rename-item"
          onClick={() => {
            const at = partMenu?.index
            setPartMenu(null)
            if (at !== undefined) setRenamingPart(at)
          }}
        >
          Rename
        </MenuItem>
        <MenuItem
          icon="duplicate"
          data-testid="object-part-clone"
          onClick={() => {
            const at = partMenu?.index
            setPartMenu(null)
            if (at !== undefined) partEdit(() => clonePart(host.slicer, p.id, at))
          }}
        >
          Clone part
        </MenuItem>
        <MenuItem
          icon="arrow-up"
          data-testid="object-part-up"
          disabled={!partMenu || partMenu.index === 0}
          onClick={() => {
            const at = partMenu?.index
            setPartMenu(null)
            if (at !== undefined) partEdit(() => movePart(host.slicer, p.id, at, at - 1))
          }}
        >
          Move up
        </MenuItem>
        <MenuItem
          icon="arrow-down"
          data-testid="object-part-down"
          disabled={!partMenu || partMenu.index >= parts - 1}
          onClick={() => {
            const at = partMenu?.index
            setPartMenu(null)
            if (at !== undefined) partEdit(() => movePart(host.slicer, p.id, at, at + 1))
          }}
        >
          Move down
        </MenuItem>
      </Menu>
      <Menu open={slotMenu !== null} onClose={() => setSlotMenu(null)} label="Filament" at={slotMenu?.at}>
        {Array.from({ length: slotCount }, (_, k) => {
          const s = slots[k]
          const part = slotMenu ? p.handle.parts.find((x) => x.name === slotMenu.part) : undefined
          return (
            <MenuItem
              key={k + 1}
              checked={part ? effectiveSlot(p, part) === k + 1 : false}
              onClick={() => {
                if (slotMenu) setPartSlot(p.id, slotMenu.part, k + 1)
                setSlotMenu(null)
              }}
            >
              {s ? slotLabel(s) : `${k + 1}, not set up`}
            </MenuItem>
          )
        })}
        {mixes.length ? <MenuSeparator /> : null}
        {mixes.map((m) => {
          const part = slotMenu ? p.handle.parts.find((x) => x.name === slotMenu.part) : undefined
          return (
            <MenuItem
              key={`mix-${m.id}`}
              data-testid="object-part-mix"
              checked={part ? effectiveSlot(p, part) === m.id : false}
              onClick={() => {
                if (slotMenu) setPartSlot(p.id, slotMenu.part, m.id)
                setSlotMenu(null)
              }}
            >
              {`Mix ${m.name}, ${m.ratio[0]}:${m.ratio[1]}`}
            </MenuItem>
          )
        })}
      </Menu>
    </li>
  )
}, sameRow)
