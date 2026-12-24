// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The one client store. Server data (store listings,
// printer status) lives in TanStack Query; this holds what the user is doing.
import { DEFAULT_UNITS, type UnitPrefs } from '../cad/units'
import type { PickKind } from '../plate/pick-filter'
import type { NamedValue } from '../cad/value-names'
import type {
  ApprovalRequest,
  Bed,
  EasyGoal,
  EasySettings,
  FilamentSlot,
  FileRef,
  PrinterInfo,
  HeightRange,
  MeshHandle,
  MeshPart,
  PlateCheck,
  PreviewBuffers,
  SettingValue,
  SliceProgress,
  SliceResult,
  Workspace,
} from '@slicerx/contracts'
import { FLUSH_DEFAULTS, type FlushSettings } from '../filament/flush-defaults'
import type { ExplodeAxis } from '@slicerx/contracts/explode'
import type { CalibId } from '../calibration/tests'
import type { SlotSetup } from '../filament/slots'
import type { MixedFilament } from '@slicerx/settings/mixed'
import type { UserPreset, PresetKind } from '../presets/store'
import type { SyncChange, Tombstone } from '../presets/sync'
import type { LayerMark } from '../plate/layer-marks'
import type { SliceStamp } from '../plate/resume-tops'
import type { Dimension } from '../geom/cad'
import type { History, Placed, Timeline } from '@slicerx/cad-history'
import type { Spool } from '../inventory/spools'
import type { QueueItem } from '../queue/queue'
import type { SendOptionId } from '../send/options'
import type { PrintSheetAsk } from '../send/print-sheet'
import { EASY_DEFAULTS, type FirstRunState, type LookAndFeelChoice, type SettingIntent, type ToolDock } from '@slicerx/contracts'
import { DEFAULT_THEME_IDS, THEME_FONT_CHOICE, type FontChoice, type ThemeFile, type ThemeIds } from '@slicerx/ui/theme'
import { setTool, toolStore } from '../plate/tools'
import { createStore, useStore } from 'zustand'
import { normalizeEasy } from '../lib/easy-values'
import { freshVary } from '../lib/sleipnir-default'
import { GENERIC_BED } from '../adapters/generic-bed'
import { loadUserThemes } from '../theme/load'
import { DEFAULT_SPACE_MOUSE, type SpaceMouseSettings } from '@slicerx/viewport/space-settings'
import { DEFAULT_APPEARANCE, DEFAULT_PLAYBACK_SPEED, hasStoredPrefs, loadPrefs, MULTI_BODY_DEFAULT, savePrefs, type Appearance, type HandPrinter, type MultiBodyPref, type PrinterBay, type Prefs } from './prefs'
import type { DryMark } from '../filament/dry-marks'
import { noteSetupOpen, setupOpenAtReload } from '../first-run/onboarding'



export type Goal = EasyGoal | 'custom'
export type PrepareLook = 'studio' | 'clay' | 'xray' | 'overhang' | 'filament'
export type CameraView = 'iso' | 'top' | 'front' | 'fit'
export type ColorMode = 'feature' | 'tool' | 'speed' | 'flow' | 'layerTime'
export type Side = 'left' | 'right'

export interface NornState {
  /**
   * The toolpath clicked in Preview: its feature, layer, where on screen the click landed, and the plate entry it
   * belongs to (null for the skirt, a shared brim, the prime tower, or a plate of one object).
   */
  pick: { feature: number; layer: number; gcodeLine: number; screen: [number, number]; objectId: string | null } | null
  /** The slice as it was before the first change made from Preview, until the person keeps or undoes the change. */
  before: {
    timeS: number
    grams: number
    preview: PreviewBuffers
    overrides: Record<string, SettingValue>
    objectSettings: Record<string, Record<string, SettingValue>>
    /** What was changed from Preview since: the plate's keys, and each object's by its source id. Undo puts back only these; all of them when absent. */
    changed?: { key: string; object?: string }[]
  } | null
  /** Draw the old paths as a faint layer under the new ones. */
  ghost: boolean
}

/** Modeling tools that work in the 3D view; their panel sits in the sidebar while one is on. */
export type CadTool = 'shape' | 'facetext' | 'array' | 'measure' | 'push' | 'sketch' | 'facesvg' | 'fillet' | 'holefit' | 'thread' | 'shell' | 'values' | 'loft' | 'sweep'
export const CAD_TOOLS: readonly CadTool[] = ['shape', 'facetext', 'array', 'measure', 'push', 'sketch', 'facesvg', 'fillet', 'holefit', 'thread', 'shell', 'values', 'loft', 'sweep']
export const isCadTool = (t: string | null): t is CadTool => t !== null && (CAD_TOOLS as readonly string[]).includes(t)

export interface PlateEntry {
  id: string
  name: string
  handle: MeshHandle
  /** Geometry in mm, Z up, for the viewport. */
  parts: MeshPart[]
  colors: string[]
  /** 4x4 column-major, mm. */
  transform: number[]
  thumb?: string
  /** Set on an instance: the id of the object it copies. Instances share the mesh. */
  instanceOf?: string
  /** Set on the objects the engine split from one model, the same key for all of them: they were one model. */
  splitOf?: string
  /**
   * Painted triangles by part index and layer (color, seam, support, fuzzy skin), as the `paint_color` style text Bambu
   * Studio and OrcaSlicer write, keyed by triangle index into the part.
   */
  paint?: PaintData
  /** Negative volumes and support blockers or enforcers, in the object's own coordinates. */
  volumes?: PlateVolumeEntry[]
  /** Locked: the object cannot be moved, rotated, scaled or rearranged until it is unlocked. */
  locked?: boolean
  /** Off keeps the object on the plate but out of the slice (Orca's toggle printable). Absent means printable. */
  printable?: boolean
  /** The filament a part prints in when it differs from the file, by part name. */
  slotOverrides?: Record<string, number>
  /** Orca key overrides for single parts, by part name. They print in the part's own area. */
  partSettings?: Record<string, Record<string, SettingValue>>
  /** Painted brim ears: [x, y, z, headRadius] in the mesh's own space, mm. Used when the brim type is painted or mouse ears. */
  brimPoints?: [number, number, number, number][]
  /** Settings by height from the project it came from (Metadata/layer_config_ranges.xml), heights from its bottom. */
  layerRanges?: import('../plate/layer-ranges').LayerRange[]
  /** Where the model came from, for the sx3mf metadata: the library model id and its creator's id. */
  source?: ModelSource
  /** Kept dimensions that start on this object. Anchors are in its mesh's own coordinates; `object` is a plate object id. */
  dimensions?: Dimension[]
  /** The CAD steps done to this object since it was imported or made (docs/cad-history.md). */
  history?: History
  /**
   * Where a design host last landed this design on the plate (cad/design-host.ts). While it still stands there, the
   * person has not moved it since, so the host may move it over to make room for another design. Not saved.
   */
  landedAt?: number[]
  /**
   * The designs this design's landing moved over to make room, with where each stood and went, the step that landed it,
   * and where it was built with the landing moves it had then: undoing that step through the design tools moves each
   * back that still stands where it went, and this design waits where it was built, so a redo lands it again. Not saved.
   */
  roomMoves?: { step: string; moves: { id: string; from: number[]; to: number[] }[]; built: number[]; placed?: Placed }
}

/** A history step open for editing: the object shows the result before it while its tool panel is open. */
/** A face or an edge picked in Model with the pick filter: the click itself, so a tool can take it as if clicked. */
export interface SubPick {
  kind: 'face' | 'edge'
  objectId: string
  partIndex: number
  triangle: number
  /** The click on the part, bed coordinates (mm). */
  point: [number, number, number]
  /** An edge as lines in bed coordinates, for drawing it: one for a straight edge, a ring for a round one. */
  lines?: { from: [number, number, number]; to: [number, number, number] }[]
  /** A round face (a hole's or a peg's wall) or a circular edge: the next slot offers Hole and Thread for it. */
  round?: boolean
}

export interface HistoryEdit {
  objectId: string
  /** The step's index in the object's history. */
  index: number
  /** The object as it was before the view rolled back; put back on finish or cancel. */
  original: PlateEntry
  /** Only looking: the part shows the result right after step `index`, and no tool is open. */
  view?: boolean
  /** The object is off the plate while the step is open: a body's first step edits on the bed with it hidden. */
  hidden?: true
}

/**
 * The design rolled back: the timeline's marker sits before its end (cad/history/rollback.ts). Each object on a plate
 * shows its body as it was at the marker; `ends` keeps every object as it is at the end, so moving to the end puts
 * it back, and holds the bodies made after the marker, which are off the plates (hidden, and not sliced) until then.
 */
export interface Rollback {
  /** The marker: how many timeline items are live. */
  at: number
  ends: { plate: string; entry: PlateEntry }[]
}

/** A modeling tool left open when Design closed, waiting to open again (cad/park.ts). Memory only. */
export interface Parked {
  /** Null when only a step was being looked at. */
  tool: CadTool | null
  /** The tool's short name and icon, for the chip and the Design tab, which load before the tool list does. */
  label?: string
  icon?: import('@slicerx/ui').IconName
  objectId: string | null
  /** The tool's fields by name, as they were. */
  fields: Record<string, unknown>
  /** The history step that was open, by id, and whether it was only being looked at. */
  historyEdit?: { stepId: string; view?: boolean }
  /** The object's transform and mesh then: picks follow a move and drop on a new mesh. */
  basis?: { transform: number[]; parts: unknown }
}

/** The plate as it is: a history step open for editing shows an earlier mesh (or hides the object), and this puts it back. */
export function fullPlate(s: Pick<AppState, 'plate' | 'historyEdit'>): PlateEntry[] {
  const edit = s.historyEdit
  if (!edit) return s.plate
  return s.plate.some((e) => e.id === edit.objectId) ? s.plate.map((e) => (e.id === edit.objectId ? edit.original : e)) : [...s.plate, edit.original]
}

export interface ProfileInfo {
  printerId: string
  /** The nozzle size in use (mm), the sizes the printer model offers, and where the size came from. */
  nozzle: number
  nozzles: number[]
  nozzleFrom: 'printer' | 'choice' | 'default'
  tier: string
  source: 'orca' | 'slicerx'
  /** The custom G-code in the layer is the text shipped for the model. */
  shippedGcode: boolean
  gcodeKeys: string[]
  limits: { nozzleMaxC?: number; bedMaxC?: number; chamberMaxC?: number }
  /** Each slot's filament preset id (`GFA00`), empty for a slot without a shipped preset; Bambu printers read it per tray. */
  filamentIds?: string[]
  /** The print profile's material (the maker's default filament type), which auto-picked spools match first. */
  materialType?: string
  /** The layer height and walls each goal gives on this printer and nozzle, which the Goal tiles show. */
  goalValues?: Record<EasyGoal, Record<string, SettingValue>>
}

export interface PresetSyncState {
  deleted: Tombstone[]
  changes: SyncChange[]
  lastAt: number
}

export type PaintLayerName = 'color' | 'seam' | 'support' | 'fuzzy'
export type PaintData = Record<number, Partial<Record<PaintLayerName, Record<number, string>>>>

export type VolumeRole = 'negative' | 'support_blocker' | 'support_enforcer' | 'modifier'

export interface PlateVolumeEntry {
  id: string
  name: string
  role: VolumeRole
  handle: MeshHandle
  /** Geometry centered on its own origin, for the viewport. */
  part: MeshPart
  /** Placement in the object's coordinates, 4x4 column-major, mm. The slice request gets it composed with the object's transform. */
  local: number[]
  /** A modifier's setting overrides, Orca keys. */
  settings?: Record<string, SettingValue>
}

export interface ModelSource {
  modelId?: string
  creatorId?: string
}

export type SliceState =
  | { status: 'idle' }
  /** `last` is the slice before this one: the screen keeps showing it, as stale, until this one lands. */
  | { status: 'running'; progress: SliceProgress | null; startedAt: number; last?: SliceResult; lastStamp?: SliceStamp }
  /** `stamp` is what the slice was made for (plate/resume-tops.ts sliceStamp); Print and Export check it (printBlock). */
  | { status: 'done'; result: SliceResult; stale: boolean; stamp?: SliceStamp }
  /** `code` names a refusal the panels act on: resume_void offers to plan the resume again or clear it. */
  | { status: 'error'; message: string; code?: 'resume_void' }

/**
 * heimdall's plate check (plate/engine-check.ts): the run or the answer for request `id`, and the slice inputs it is
 * for (by reference), so an answer counts only while the plate is still as it was asked about. `slow` is a run that has
 * taken long enough for the warning to say so.
 */
export interface PlateCheckState {
  status: 'idle' | 'running' | 'done' | 'error'
  id: number
  inputs: Readonly<Record<string, unknown>> | null
  result: PlateCheck | null
  slow: boolean
}

export interface PendingApproval {
  requests: ApprovalRequest[]
  /** Preflight results: errors block Approve, warnings are shown for the person to weigh. */
  checks?: { errors: string[]; warnings: string[] }
  /** A statement the approve button confirms, such as "The bed is clear". Pressing the button is the answer. */
  confirm?: string
  /** The approve button's label when it carries `confirm`, the statement first: "Bed is clear, start print". */
  go?: string
  /** What approving lets the app do, when the card's work says it better than its permission class (approval-note.ts). */
  allows?: string
  approve: () => Promise<void>
  deny: () => Promise<void>
}

export interface AppState {
  workspace: Workspace
  /** The plate tabs' mode: mimir (modeling by chat), Design (modeling) or Slice (the plate). Session only; it starts from `modelModeDefault`. */
  modelMode: ModelMode
  /** The mode the first tab opens in on launch (Settings > Look and feel, first run). Changing it never moves the open session. */
  modelModeDefault: 'slice' | 'design'
  /** A dev or test build (host.build.dev), set once at mount. Session only. */
  devBuild: boolean
  /** How Slice shows the slice: solid models, layer lines on them, or the toolpaths in their place (the default). */
  sliceLook: SliceLook
  /** Expanded (true) or collapsed to an icon rail (false), per workspace and side. */
  rails: Prefs['rails']
  commandOpen: boolean
  recents: string[]
  /** Settings > Look and feel: text size and weight, contrast, color vision (toolpaths included), density and accent. */
  appearance: Appearance
  /** Slice sidebar sections folded to their summary line. */
  sidebarFolds: Record<string, boolean>
  /** Preview draws the moving toolhead; the rack, dock, chute and wiper show either way. */
  showToolhead: boolean
  /** Preview draws the gantry beam over the head and a docked head's carriage (a gantry strike shows the beam either way). */
  showGantry: boolean
  /** Preview playback speed, times real time (PLAYBACK_SPEEDS). */
  playbackSpeed: number
  /** Preview playback keeps the camera on the nozzle. */
  followNozzle: boolean
  toast: { id: number; text: string; tone?: 'ok' | 'info' | 'warn' | 'error'; action?: ToastAction; dismissible?: boolean; onDismiss?: () => void; persist?: boolean; key?: string; replaces?: string; secondLine?: boolean } | null
  /**
   * What the last open or import says (the printer it opened on, the settings it applied, "Added cube.stl"): one line in
   * the left pane under the printer card, with its action, until dismissed or replaced. Never over the view. Not saved.
   */
  openNote: { id: number; text: string; action?: ToastAction; details?: string; wrap?: boolean } | null
  /** A standing notice about the 3D view (drawn without hardware acceleration), or null. A phone shows it as an icon in the top bar instead of a toast. */
  viewNotice: string | null
  aboutOpen: boolean
  /** The Settings dialog, and the section it opens on. */
  settingsOpen: boolean
  settingsSection: string | null
  /** The approval card on screen, if any. Only its buttons can resolve it. */
  approval: PendingApproval | null
  bed: Bed
  plate: PlateEntry[]
  plateLoading: boolean
  /**
   * An open that starts a project (a fresh open, or a project onto an empty plate) is in progress: the 3D view and the
   * panels it changes wait for it and show its plate, printer, filaments and settings once, when it ends. Not saved.
   */
  revealHold: boolean
  /**
   * The example plate a session starts with is loading, and its printer profile with it: like an opened project, it
   * then waits for Slice (state/auto-slice.ts) rather than slicing by itself at launch. Not saved.
   */
  exampleSeeding: boolean
  /**
   * An open in progress whose model is already on the plate as it will stay unless the open changes it (a binary STL
   * shown from its own triangles): the slice may start before the open ends. A change the open makes to the plate
   * stales that slice as any edit does.
   */
  sliceDuringOpen: boolean
  /** A long arrange or fill the bed in progress: layouts tried and planned. */
  arranging: { done: number; total: number } | null
  /** heimdall's plate check before a slice, on a host with an engine (plate/engine-check.ts). Not saved. */
  plateCheck: PlateCheckState
  selection: string | null
  /** Every selected object, primary included. Stale when it does not contain `selection`; use selectedIds(). */
  selectedIds: string[]
  printerId: string | null
  /** Per extruder printable areas of the selected printer (dual nozzle only), loaded from its profile. */
  extruderAreas: [number, number][][]
  /** The nozzle reach zone the legend points at, for the viewport to brighten. */
  zoneHover: string | null
  easy: EasySettings
  goal: Goal
  /** The goal the settings started from: picked on the Goal tiles, and the tier of the maker's presets while edited. */
  goalBase: EasyGoal
  overrides: Record<string, SettingValue>
  expertOpen: boolean
  look: PrepareLook
  camera: CameraView
  /** Bumped on every camera command so choosing the same view twice still moves the camera. */
  cameraSeq: number
  slice: SliceState
  /** Slices finished this session, so a check can tell a new slice from the one already on screen. */
  slicesDone: number
  preview: PreviewBuffers | null
  colorMode: ColorMode
  /** The person chose the toolpath colors (the Color by menu, a command, a warning); a new slice keeps their choice. */
  colorModePicked: boolean
  /** The colors the last slice chose by itself: filament when it prints with more than one, else feature type. */
  colorModeAuto: 'tool' | 'feature' | null
  layerHi: number
  /** The toolpath legend is open below its chip (the chip's list button, or the look's legend key). Kept between sessions. */
  legendOpen: boolean
  /** The jump to a layer field is open in the playback bar (the look's jump key, or a click on the layer number). */
  layerJump: boolean
  /** First drawn layer, 1 based (the bottom handle of the layer slider). */
  layerLo: number
  /** 0 to 1: how much of the top visible layer is drawn. */
  moveCut: number
  /** Playback is inside the tool change before `segment`, `seconds` into it (`fixed`: the firmware's seconds of it). */
  toolChange: { segment: number; seconds: number; fixed: number } | null
  /**
   * The preview's print runs in an IDEX copy mode (duplication or mirror), read from its start G-code after the slice:
   * both carriages print at once, so Preview plays no tool change. Holds the preview it was read from.
   */
  copyMode: { preview: PreviewBuffers; mode: 'duplicate' | 'mirror' } | null
  /** heimdall: the collision the list has selected (index into the slice's collisions). */
  strikePick: number | null
  /** heimdall: playback runs up to this print time and stops on it; `seq` tells two jumps to one moment apart. */
  strikeJump: { timeS: number; seq: number } | null
  /** The strike the pointer is over in the collision list: its mark shows on any layer. */
  strikeHover: number | null
  /**
   * Show me on a refused slice: the spot it names (plate frame, mm), the excluded area it enters if it names one, and
   * the refusal it belongs to. The mark shows while that refusal is the slice on screen.
   */
  refusalSpot: { x: number; y: number; z: number; area: [number, number][] | null; slice: SliceState } | null
  /** The parts a warning or a collision row picked: a ring marks each on the bed while they are the selection. */
  pickRing: string[] | null
  shortcutsOpen: boolean
  /** A prompt handed to the Pilot workspace by a command; it clears it once started. */
  pilotPrompt: string | null
  fleetRefresh: number
  /** Files are being dragged over the window; drop targets glow. */
  dragging: boolean
  /** A scrub or slider drag is changing the print; Auto slice waits for its release (state/live-edit.ts). */
  liveEdit: boolean
  scheme: 'dark' | 'light'
  /** What the viewport reports it renders with, for the status line. */
  viewportBackend: string
  /** What the right pane last showed when it was open (lib/right-attention.ts): its tab glows for anything newer. Not saved. */
  rightSeen: string | null
  /**
   * The project (its `jobSeq`) whose right pane the person shut by hand in this session, null when they did not. A
   * slice never opens the pane either way; app clients read this back. Not saved.
   */
  rightShut: number | null
  /** The stored look and feel, or null before one is chosen (the edition default applies). */
  lookAndFeel: LookAndFeelChoice | null
  /** Follow the operating system's light or dark setting instead of `scheme`. */
  themeFollowsSystem: boolean
  /** Which theme fills the dark and the light slot. */
  themeIds: ThemeIds
  /** Themes the person imported or put in the themes folder. */
  userThemes: ThemeFile[]
  /** The files of the bundled themes in use (both slots), kept so startup needs only them. */
  themeCache: ThemeFile[]
  /** Themes read from the desktop themes folder. Not saved: the folder is the source. */
  folderThemes: ThemeFile[]
  /** The person's font choice; "theme" follows the theme's suggestion. */
  fonts: FontChoice
  settingsMode: SettingsMode
  tooltips: { enabled: boolean; media: boolean }
  /** Slice in the background after every edit; off shows the Slice button. */
  autoSlice: boolean
  /** With autoSlice on: slice in the background only when the slice is expected to be quick (Auto), or always. state/auto-slice-mode.ts */
  autoSliceBySize: boolean
  /** A model file with several separate bodies: ask, or always one object with parts, or always separate objects. */
  multiBodyImport: MultiBodyPref
  /** The question for a file of several bodies, while it is open. Not saved. */
  multiBodyPrompt: { name: string; bodies: number } | null
  /** Auto slice held the plate's slice (a big plate, an opened project, the example at launch): it waits for Slice, with a note. Not saved. */
  sliceHeld: boolean
  /** With sliceHeld: the hold comes from an opened project, not from the plate's size (the footer names the reason). Not saved. */
  heldByOpenedProject: boolean
  cadTools: boolean
  /** What a kWh costs the person and the currency symbol in front of it, for the electricity estimate. */
  electricity: { pricePerKwh: number; symbol: string }
  /** Display units for lengths in Model: mm or in, and their precision (cad/units.ts). Data stays in mm. */
  units: UnitPrefs
  /** Draw every kept dimension, not only those of the selected object. */
  showDimensions: boolean
  /** The project's named values (cad/values.ts), saved with the project. */
  namedValues: NamedValue[]
  /** The nozzle size (mm) chosen for each printer id. */
  printerNozzles: Record<string, number>
  /** Each extruder's nozzle on printers with more than one, by printer id, in the slicer's extruder order (left first on an H2D). */
  printerExtruders: Record<string, import('./prefs').ExtruderNozzle[]>
  /**
   * Klipper tool changers by printer id: the docks the printer's `[tool]` sections gave when setup read it over Moonraker
   * (empty when it gave none it could read). An entry makes Preview play the printer's changes at its docks.
   */
  printerDocks: Record<string, ToolDock[]>
  toolheadSkipMatching: Record<string, boolean>
  /** Printers added by hand that no host knows. They join the host's printers (lib/hand-printers). */
  handPrinters: HandPrinter[]
  /** Bays printers stand in, in the order Printers lists them. */
  bays: PrinterBay[]
  /** The bay each printer stands in, by printer id. */
  printerBays: Record<string, string>
  /** Printers shows one grid of all printers, or a section per bay. */
  printersView: 'all' | 'bay'
  /** The nozzle size the connected printer reports, by printer id. It wins over the choice. */
  nozzleReported: Record<string, number>
  /** Easy controls the person moved off the quality tier. Only these change the maker's process values. */
  easyTouched: string[]
  /** The printer model the slice follows (vendor and model), set from the connected printer. */
  printerModel: { id?: string; vendor: string; model: string } | null
  /** The printer, filament and process layer under the Easy choices, or null when no profile matches. */
  profile: ProfileInfo | null
  /** Pause, color change and custom G-code marks by plate id. */
  layerMarks: Record<string, LayerMark[]>
  /** Pane sizes in px by "look:pane". */
  paneSizes: Record<string, number>
  /** Profile sync bookkeeping: deletions, the change notes and when files were last merged. */
  presetSync: PresetSyncState
  /** Spools from the Spoolman plugin; null until read. */
  spools: Spool[] | null
  /** Slot number to the Spoolman spool id the person linked it to. */
  spoolLinks: Record<number, number>
  queue: QueueItem[]
  /** Sections whose second tier the person opened with More (Simple mode). */
  moreOpen: Record<string, boolean>
  firstRun: FirstRunState | null
  /** The setup flow on screen, and the step it opened at; `byHand` opens the printer step on the hand-made form. Null when closed. */
  /** Setup is open at this step. `since` limits it to the steps newer than that onboarding version (a changed onboarding after alpha); `rerun` marks a run that opened by itself because onboarding changed. */
  setup: { step: SetupStep; byHand?: boolean; since?: number; rerun?: boolean } | null
  crashReports: boolean
  /** Settings > mimir: share mimir cloud sessions to improve mimir (on by default). Sent only to mimir cloud. */
  mimirShare: boolean
  /** Settings > Memory: save mimir's notes without the chip that asks first (off by default). */
  mimirRememberWithoutAsking: boolean
  /** Settings > Memory: copy mimir's notes to the signed-in account, where the edition offers it (off by default). */
  mimirMemorySync: boolean
  /** The mimir cloud notice version read before the first chat, or null until then. */
  mimirNotice: number | null
  /** Settings > Appearance > Motion; null until picked, which means the edition's default. */
  motion: 'system' | 'full' | 'reduced' | null
  /** Settings > Controls > 3D mouse (@slicerx/viewport spacemouse.ts). Off until turned on. */
  spaceMouse: SpaceMouseSettings
  /** The pre-alpha agreement accepted on this install, or null. */
  agreement: { version: number; acceptedAt: string } | null
  /** The agreement covers the window until it is accepted (pre-alpha builds). */
  agreementOpen: boolean
  /** Random id of this install, for bug reports. Made on first use. */
  installId: string | null
  /** Help, Report a bug. */
  bugReportOpen: boolean
  /** What a screen that offers "Send a report" fills the form with (title and what happened). Cleared when the dialog takes it. */
  bugReportDraft: { title: string; happened: string } | null
  /** "Do not use mimir" in setup: hides the panel and sends nothing to a model. */
  setupPilotOff: boolean
  /** The person chose to slice without a printer, so launch stops opening printer setup when there is none. */
  noPrinter: boolean
  /** mimir's switch and connection. Null on installs from before setup asked: mimir stays on there. Fresh installs start at `unset`. */
  pilot: PilotPref | null
  /** Every plate of the project. The active plate's objects live in `plate`; its entry here holds them only while another plate is active. */
  plates: PlateMeta[]
  activePlate: string
  /** Per-object setting overrides by object id, in Orca keys. */
  objectSettings: Record<string, Record<string, SettingValue>>
  /** What Print settings edits while objects are selected: the plate (the default) or the selection. plate/scope.ts */
  settingsScope: 'plate' | 'objects'
  /** A part picked in an object's tree: with that object alone selected, the object scope is that part. */
  scopePart: { id: string; part: string } | null
  /** What the connected printer reports for its filament slots; the AMS panel keeps it current. */
  printerSlots: FilamentSlot[]
  /** The selected printer's `nozzle_volume` from its profile, the base of every flush volume. */
  printerNozzleVolume: number
  /** The prime tower: the engine picks the spot while auto is on; moving it by hand turns auto off. x and y are the front left corner, mm. */
  tower: { auto: boolean; x: number; y: number }
  /** An opened project's own flush volumes, kept while its slots are as the file has them (filament/project-kept.ts). */
  projectFlush: import('../filament/project-kept').ProjectFlush | null
  /** The tower stands where the opened project put it; a new project sets it back to auto. */
  towerFromProject: boolean
  /**
   * While the tower stands where the opened project put it: each of its plates' own spot by plate id, null where the
   * engine places it. `tower` is the shown plate's; a plate not listed (one added later) follows `tower`.
   */
  projectTowers: Record<string, { x: number; y: number } | null>
  /** The tower is the selected thing in the 3D view. */
  towerSelected: boolean
  /** Slots set by hand, by 1-based slot number. */
  slotSetup: Record<number, SlotSetup>
  /** The open project file's filament colors (filament_colour), by slot: slot n is index n - 1. */
  fileSlotColors: string[]
  /** The open project file's filament makers (filament_vendor), by slot as fileSlotColors, '' where it names none. */
  fileSlotVendors: string[]
  /** The open project file's filament types (filament_type), by slot as fileSlotColors, '' where it names none. */
  fileSlotTypes: string[]
  flush: FlushSettings
  /** Preset matches for what the printer reports, by slot; the AMS panel fills it from the filament presets. */
  slotMatch: Record<number, Pick<SlotSetup, 'brand' | 'family' | 'vendor'>>
  /** The slot being edited (1-based) and the flush volume dialog. */
  slotDialog: number | null
  /**
   * The project's mixed filaments: two loaded filaments printed on alternating layers in a ratio, under a filament
   * number of their own that means the same mix on every plate.
   */
  mixes: MixedFilament[]
  /** The mixed filament being edited (its filament number), 'new' for one being made, or null. Not saved. */
  mixDialog: number | 'new' | null
  /** The filament slot hovered or focused in the Slice sidebar's rail (and the legend): the viewport picks it out. Not saved. */
  hoverSlot: number | null
  /**
   * Exploded view of the selected objects with 2 parts or more (plate/explode.ts): how far apart the parts are drawn (0
   * to 100 percent) and along which axis. Display only: no slice, export, undo step or saved project reads it, and it
   * goes back to 0 when the selection changes or a project opens. Not saved.
   */
  explode: { spread: number; axis: ExplodeAxis }
  /** An edit tool holds the parts where they print (the view's explodehold): the Spread control waits, disabled. Not saved. */
  explodeHeld: boolean
  /** The body whose timeline item is hovered: the tree picks it out. Not saved. */
  hoverBody: string | null
  /** The filament rail lists the slots nothing on the plate uses too. Not saved. */
  showUnusedSlots: boolean
  flushOpen: boolean
  calibrationOpen: boolean
  /** The filament slot the calibration dialog opens for (from its card), or null for the first. */
  calibrationSlot: number | null
  /**
   * Print the rest from this height: set by the rescue screen, read by the next slice. The failed job's layer tops keep
   * the layer numbers the same; they hold for the plate they were planned on (`plate`) while its slice inputs stay as
   * they were (`inputs`, sliceInputsKey in plate/resume-tops.ts), and are left out after a plate switch or an edit.
   */
  resume: { plan: { resumeLayer: number; printedHeightMm: number }; declareZ?: boolean; layerTopsMm?: number[]; plate?: string; inputs?: string } | null
  /** norn, edit from Preview: the clicked toolpath, and the slice before a change made there (time, grams and its paths, for the comparison). */
  norn: NornState
  /** The projects dialog: unsaved work offered back after a crash, or the recent projects. */
  projectsDialog: 'recover' | 'recent' | null
  /** Asking whether to save before something replaces the project. `what` finishes "before you ...". */
  unsavedPrompt: { what: string } | null
  /**
   * Printer G-code an opened project carries that is not the printer's stock text, waiting for a person to choose it or
   * the profile's (`asking` while the dialog is open). Until then the plate slices with the profile's.
   */
  projectGcode: { source: string; changes: import('@slicerx/settings').GcodeChange[]; asking: boolean } | null
  /** Engine review read-back for original imported scripts; this is not a person's approval. */
  projectScriptReviews: { source: string; records: import('../project/script-review').ProjectScriptReview[] } | null
  /**
   * The last opened project's values for keys no setting models, as its file holds them. A printer G-code the plate
   * slices with that names one of them gets the project's value (scriptKeyValues), as sx slice <project.3mf> renders it.
   */
  projectScriptKeys: Record<string, SettingValue> | null
  /**
   * Setting keys an opened project brought (print settings, part and modifier settings). A slice the engine refuses
   * over one of them drops that key, says so, and slices again, so one bad value in a file never blocks the plate.
   * `prior` is what the person had for each print setting the project changed (null: not set), so clearing the
   * project puts those back.
   */
  projectSettings: { source: string; keys: string[]; prior?: Record<string, SettingValue | null> } | null
  /**
   * What the last opened project's own settings (another slicer's) did not carry over, and the engine choices and walls
   * SlicerX used: Settings > Presets shows it in the import report.
   */
  projectImport: { name: string; report: import('@slicerx/settings').ImportReport } | null
  /** The printer an opened project was made for, while the project is open (project/project-printer.ts). */
  projectPrinter: ProjectPrinter | null
  /** Another slicer's project added to a plate that has objects, waiting for "Open as project" or "Import geometry only". */
  projectOpenAsk: { source: string } | null
  /** The printer list on the Printer card is open. */
  printerChooserOpen: boolean
  /** G-code overrides a person chose from a project, by key, as they chose them. An edit since makes the key untrusted again. */
  vouchedGcode: Record<string, SettingValue>
  /** The file the project was opened from or last saved to. Save writes over a .sx3mf without asking. */
  projectFile: FileRef | null
  /** Counts jobs opened as a new project (a fresh open, or a project onto an empty plate); Model's reveal plays on a change. */
  jobSeq: number
  /** The object tool whose dialog is open (cut, hollow and so on). */
  objectTool: 'cut' | 'hole' | 'hollow' | 'simplify' | CadTool | null
  /** A CAD history step being edited, or null. Not an edit itself: undo and autosave skip the rollback. */
  historyEdit: HistoryEdit | null
  /**
   * The design timeline: every body's steps and the sketches they use, in the order made, and the rollback marker
   * (docs/cad-history.md). Each object's `history` is its view of it; plate/timeline.ts keeps the two in step.
   */
  timeline: Timeline
  /** Set while the timeline is rolled back. */
  rollback: Rollback | null
  /** What a click picks in Model: whole objects, faces, edges (plate/pick-filter.ts). Session only. */
  pickFilter: PickKind[]
  /** Faces and edges picked in Model before a tool opens; the tool takes them as if clicked (cad/panel-kit.tsx). */
  subPicks: SubPick[]
  /** The modeling tool waiting while Design is closed, shown as a chip in Slice and a dot on the Design tab. */
  parked: Parked | null
  /** A setting the command bar is sending the person to: Expert settings scroll to it, or Printer settings search for it. */
  settingFocus: { key: string; label: string } | null
  /** The settings tab open in Advanced and Expert (expert-settings.tsx). */
  settingsTab: SettingIntent
  /** Sections of the settings tabs opened (true) or closed (false) by hand, by "tab/section"; the rest take their default. */
  settingsSections: Record<string, boolean>
  /** Settings pinned above the tabs, in pin order. */
  settingsPins: string[]
  /** The printer bridge (sx-link) connection, and a counter that changes whenever the host's printers do. */
  /** `hubKey`: the key of the connected hub. `presentedKey`: after a hub mismatch, the key the program on the port proved. */
  /** `reconnecting`: a desktop bridge whose connection dropped, coming back on its own (`attempt` counts from 1). */
  bridgeStatus: { state: 'off' | 'connecting' | 'on' | 'error' | 'reconnecting'; message?: string; hubKey?: string; presentedKey?: string; attempt?: number }
  linkEpoch: number
  /** Connected apps the hub has (Settings, Connected apps): address and whether a key is stored, never the key. */
  connectedApps: { id: string; baseUrl: string; hasSecret: boolean }[]
  printerSettingsOpen: boolean
  /** Presets the person saved, and the one of each kind in use. */
  userPresets: UserPreset[]
  activePresets: Partial<Record<PresetKind, string>>
  /** The printer whose camera is open in the player. */
  cameraPlayer: Pick<PrinterInfo, 'id' | 'name'> | null
  /** Last print options chosen per printer id. */
  sendChoices: Partial<Record<string, Partial<Record<SendOptionId, boolean>>>>
  /** "It's dry" answers to the drying note, per printer and slot (filament/dry-marks.ts). */
  dryMarks: Record<string, DryMark>
  /** The Print sheet while it waits for an answer; its check fills in once the file is exported. */
  printSheet: PrintSheetAsk | null
  /** Calibration plates by plate id: what they test and the height bands to slice with. */
  calibration: Record<string, CalibrationRun>
}

export interface CalibrationRun {
  test: CalibId
  /** The filament slot the test printed in; its result is kept for that slot's spool. */
  slot?: number
  /** The values the model steps through, in print order. */
  values: number[]
  /** What the test was built with, so a measurement is read against it. */
  params: Record<string, number>
  /** For towers that change a firmware setting per band: custom G-code at layers, sent with the slice. */
  layerGcode?: { layer: number; kind: 'custom'; gcode: string }[]
  /** For tool path tests (pressure advance lines and pattern): the G-code body that replaces the placeholder's own. */
  body?: string
  /** The firmware commands of each band by its value, for results that are set in the printer and not the profile. */
  bandGcode?: Record<string, string>
  ranges: HeightRange[]
  instructions: string[]
  /** The new spool plate: every test on it, each read on its own. `test`, `values` and `params` above are the first one's. */
  combined?: CalibrationPart[]
}

export interface CalibrationPart {
  test: CalibId
  values: number[]
  params: Record<string, number>
}

export interface PlateSettings {
  /** Bed surface; absent means the project's plate type, else the printer's default. */
  bedType?: 'cool' | 'engineering' | 'high-temp' | 'textured-pei' | 'smooth-pei' | 'textured-cool' | 'supertack'
  /** Print all objects layer by layer, or one object after another; absent follows the Print sequence setting (Orca's "same as global"). */
  sequence?: 'by-layer' | 'by-object'
  /** Filament slots in printing order; absent means slot order. */
  filamentOrder?: number[]
  /** Color swaps: the slot a part's own slot prints in on this plate. Absent slots print as themselves. */
  slotMap?: Record<number, number>
  /**
   * On a printer with two extruders fed by their own AMS: the extruder of each slot (index slot - 1, 1 the left,
   * 2 the right) set by hand. Absent means the slicer picks it.
   */
  nozzleMap?: number[]
  /**
   * On a printer whose hotends are its tools (the H3C): the tool of each slot (index slot - 1, from 1) set by hand.
   * Absent means the slicer picks them.
   */
  hotendMap?: number[]
  /**
   * The plate's own layer heights (plate/layer-profile.ts): [height above the bed, layer height] in mm, rising. When
   * set, the plate slices at the layers it gives, in place of sleipnir's plan and the fixed layer height. A new plate
   * never inherits it.
   */
  layerProfile?: [number, number][]
}

/**
 * A project's own printer: our profile for the printer and nozzle the file was made for. It exports G-code and slices
 * with the project's machine G-code (`gcodeKeys`). `parked` holds what stays with it while the plate slices for
 * another printer; `previousPrinterId` is the printer chosen before the project opened.
 */
export interface ProjectPrinter {
  id: string
  name: string
  vendor: string
  model: string
  profileId: string
  nozzle: number
  source: string
  previousPrinterId: string | null
  gcodeKeys: string[]
  recognizedGcodeKeys?: string[]
  /** The printer settings the project's file brought (`projectOwnPrinterSettings`), which stay with this printer too. */
  printerKeys?: string[]
  parked: Record<string, SettingValue> | null
}

export interface PlateMeta {
  id: string
  name: string
  objects: PlateEntry[]
  settings: PlateSettings
}

export type SettingsMode = 'simple' | 'advanced' | 'expert' | 'developer'

export interface PilotPref {
  /** on: a model is connected. unset: never connected, so mimir shows and offers the connect step. off: turned off on purpose in Settings. */
  mode: 'on' | 'off' | 'unset'
  provider?: 'openai' | 'anthropic' | 'local' | 'mimir-cloud'
  baseUrl?: string
  model?: string
}

/** mimir runs (and may call a model) only when this is true. */
export function pilotOn(s: Pick<AppState, 'pilot'> = get()): boolean {
  return s.pilot === null || s.pilot.mode === 'on'
}

/**
 * What mimir shows: `on` is the assistant, `connect` is the connect step (nothing is sent to a
 * model in that state), `off` hides it everywhere. Only Settings, or "Do not use mimir" in the
 * old setup, turns it off.
 */
export function pilotState(s: Pick<AppState, 'pilot' | 'setupPilotOff'> = get()): 'on' | 'connect' | 'off' {
  if (pilotOn(s)) return 'on'
  return s.pilot?.mode === 'unset' && !s.setupPilotOff ? 'connect' : 'off'
}
export type SetupStep = 'welcome' | 'theme' | 'look' | 'open' | 'mimir' | 'cad' | 'pilot' | 'printer' | 'done'

/** Electricity price until the person sets one: $0.15 per kWh. */
export const DEFAULT_ELECTRICITY = { pricePerKwh: 0.15, symbol: '$' }

const firstLaunch = !hasStoredPrefs()
// setup that was open when this tab reloaded opens again on the step it was on
const setupAtReload = firstLaunch ? null : setupOpenAtReload()
const prefs = loadPrefs()
const freshEasy = (easy: EasySettings): EasySettings => ({ ...easy, varyLayerHeight: freshVary({ easy, easyTouched: prefs.easyTouched ?? [], goal: prefs.goal }) })

export const appStore = createStore<AppState>()(() => ({
  workspace: prefs.workspace,
  modelMode: prefs.modelModeDefault ?? 'slice',
  modelModeDefault: prefs.modelModeDefault ?? 'slice',
  devBuild: false,
  sliceLook: prefs.sliceLook ?? 'toolpaths',
  rails: sessionRails(prefs.rails),
  commandOpen: false,
  recents: prefs.recents,
  appearance: prefs.appearance ?? DEFAULT_APPEARANCE,
  sidebarFolds: prefs.sidebarFolds ?? {},
  showToolhead: prefs.showToolhead ?? true,
  showGantry: prefs.showGantry ?? false,
  playbackSpeed: prefs.playbackSpeed ?? DEFAULT_PLAYBACK_SPEED,
  followNozzle: prefs.followNozzle ?? false,
  toast: null,
  openNote: null,
  viewNotice: null,
  aboutOpen: false,
  settingsOpen: false,
  settingsSection: null,
  approval: null,
  bed: { ...GENERIC_BED },
  plate: [],
  plateLoading: false,
  revealHold: false,
  exampleSeeding: false,
  sliceDuringOpen: false,
  arranging: null,
  plateCheck: { status: 'idle', id: 0, inputs: null, result: null, slow: false },
  selection: null,
  selectedIds: [],
  printerId: prefs.printerId,
  extruderAreas: [],
  zoneHover: null,
  // Every start is a fresh plate: sleipnir is on unless the person chose otherwise (lib/sleipnir-default.ts).
  easy: freshEasy(normalizeEasy(prefs.easy ? { ...EASY_DEFAULTS, ...prefs.easy } : EASY_DEFAULTS)),
  goal: prefs.goal,
  goalBase: prefs.goalBase ?? (prefs.goal === 'custom' ? 'standard' : prefs.goal),
  overrides: {},
  expertOpen: false,
  look: 'studio',
  camera: 'iso',
  cameraSeq: 0,
  slice: { status: 'idle' },
  slicesDone: 0,
  preview: null,
  colorMode: 'feature',
  colorModePicked: false,
  colorModeAuto: null,
  layerHi: 0,
  legendOpen: prefs.legendOpen ?? false,
  layerJump: false,
  layerLo: 1,
  moveCut: 1,
  toolChange: null,
  copyMode: null,
  strikePick: null,
  strikeJump: null,
  strikeHover: null,
  refusalSpot: null,
  pickRing: null,
  shortcutsOpen: false,
  pilotPrompt: null,
  fleetRefresh: 0,
  dragging: false,
  liveEdit: false,
  viewportBackend: '',
  rightSeen: null,
  rightShut: null,
  scheme: prefs.scheme,
  lookAndFeel: (prefs.lookAndFeel ?? null) as LookAndFeelChoice | null,
  themeFollowsSystem: prefs.themeFollowsSystem ?? false,
  themeIds: prefs.themeIds ?? DEFAULT_THEME_IDS,
  userThemes: loadUserThemes(prefs.userThemes),
  themeCache: loadUserThemes(prefs.themeCache),
  folderThemes: [],
  fonts: prefs.fonts ?? THEME_FONT_CHOICE,
  settingsMode: prefs.settingsMode ?? 'simple',
  tooltips: prefs.tooltips ?? { enabled: true, media: true },
  autoSlice: prefs.autoSlice ?? !noAutoSliceDefault(),
  autoSliceBySize: prefs.autoSliceBySize ?? !alwaysAutoSliceDefault(),
  multiBodyImport: prefs.multiBodyImport ?? MULTI_BODY_DEFAULT,
  multiBodyPrompt: null,
  sliceHeld: false,
  heldByOpenedProject: false,
  cadTools: prefs.cadTools ?? true,
  electricity: prefs.electricity ?? DEFAULT_ELECTRICITY,
  units: prefs.units ?? DEFAULT_UNITS,
  showDimensions: false,
  namedValues: [],
  printerNozzles: prefs.printerNozzles ?? {},
  printerExtruders: prefs.printerExtruders ?? {},
  printerDocks: prefs.printerDocks ?? {},
  toolheadSkipMatching: prefs.toolheadSkipMatching ?? {},
  handPrinters: prefs.handPrinters ?? [],
  bays: prefs.bays ?? [],
  printerBays: prefs.printerBays ?? {},
  printersView: prefs.printersView ?? 'all',
  nozzleReported: {},
  easyTouched: prefs.easyTouched ?? [],
  printerModel: null,
  profile: null,
  layerMarks: {},
  paneSizes: prefs.paneSizes ?? {},
  presetSync: (prefs.presetSync ?? { deleted: [], changes: [], lastAt: 0 }) as PresetSyncState,
  spools: null,
  spoolLinks: (prefs.spoolLinks ?? {}) as Record<number, number>,
  queue: (prefs.queue ?? []) as QueueItem[],
  moreOpen: {},
  firstRun: (prefs.firstRun ?? null) as FirstRunState | null,
  // Setup opens by itself only on an install that has never stored anything, or again after a reload in the middle of it.
  setup: firstLaunch ? { step: 'welcome' } : setupAtReload ? { step: setupAtReload } : null,
  crashReports: prefs.crashReports ?? false,
  mimirShare: prefs.mimirShare ?? true,
  mimirRememberWithoutAsking: prefs.mimirRememberWithoutAsking ?? false,
  mimirMemorySync: prefs.mimirMemorySync ?? false,
  mimirNotice: prefs.mimirNotice ?? null,
  motion: prefs.motion ?? null,
  spaceMouse: prefs.spaceMouse ?? DEFAULT_SPACE_MOUSE,
  agreement: prefs.agreement ?? null,
  agreementOpen: false,
  installId: prefs.installId ?? null,
  bugReportOpen: false,
  bugReportDraft: null,
  setupPilotOff: prefs.setupPilotOff ?? false,
  noPrinter: prefs.noPrinter ?? false,
  // A fresh install has no model: mimir shows the connect step until the person connects one.
  pilot: (prefs.pilot ?? (firstLaunch ? { mode: 'unset' } : null)) as PilotPref | null,
  plates: [{ id: 'plate-1', name: 'Plate 1', objects: [], settings: {} }],
  activePlate: 'plate-1',
  objectSettings: {},
  settingsScope: 'plate',
  scopePart: null,
  printerSlots: [],
  printerNozzleVolume: 0,
  tower: { auto: true, x: 0, y: 0 },
  projectFlush: null,
  towerFromProject: false,
  projectTowers: {},
  towerSelected: false,
  slotSetup: {},
  fileSlotColors: [],
  fileSlotVendors: [],
  fileSlotTypes: [],
  flush: FLUSH_DEFAULTS,
  slotMatch: {},
  slotDialog: null,
  mixes: [],
  mixDialog: null,
  hoverSlot: null,
  explode: { spread: 0, axis: 'radial' },
  explodeHeld: false,
  hoverBody: null,
  showUnusedSlots: false,
  flushOpen: false,
  calibrationOpen: false,
  calibrationSlot: null,
  resume: null,
  norn: { pick: null, before: null, ghost: false },
  projectsDialog: null,
  unsavedPrompt: null,
  projectGcode: null,
  projectScriptReviews: null,
  projectScriptKeys: null,
  projectSettings: null,
  projectImport: null,
  projectPrinter: null,
  projectOpenAsk: null,
  printerChooserOpen: false,
  vouchedGcode: {},
  projectFile: null,
  jobSeq: 0,
  objectTool: null,
  historyEdit: null,
  timeline: { bodies: [], items: [], marker: 0 },
  rollback: null,
  pickFilter: ['face'],
  subPicks: [],
  parked: null,
  settingFocus: null,
  settingsTab: (prefs.settingsTab ?? 'quality') as SettingIntent,
  settingsSections: prefs.settingsSections ?? {},
  settingsPins: prefs.settingsPins ?? [],
  bridgeStatus: { state: 'off' },
  linkEpoch: 0,
  connectedApps: [],
  printerSettingsOpen: false,
  userPresets: [],
  activePresets: (prefs.activePresets ?? {}) as Partial<Record<PresetKind, string>>,
  cameraPlayer: null,
  sendChoices: prefs.sendChoices ?? {},
  dryMarks: prefs.dryMarks ?? {},
  printSheet: null,
  calibration: {},
}))

/** Browser tests drive the Slice button, so they turn the default off with this session flag. A saved choice always wins. */
function noAutoSliceDefault(): boolean {
  try {
    return sessionStorage.getItem('sx-no-auto-slice') === '1'
  } catch {
    return false
  }
}

/** Browser tests that turn auto slice on check the background slice, so it starts as Always there, not Auto. */
function alwaysAutoSliceDefault(): boolean {
  try {
    return sessionStorage.getItem('sx-auto-slice-always') === '1'
  } catch {
    return false
  }
}


const PERSISTED = ['workspace', 'modelModeDefault', 'sliceLook', 'rails', 'recents', 'appearance', 'sidebarFolds', 'showToolhead', 'showGantry', 'playbackSpeed', 'followNozzle', 'legendOpen', 'easy', 'goal', 'goalBase', 'printerId', 'scheme', 'lookAndFeel', 'themeFollowsSystem', 'themeIds', 'userThemes', 'themeCache', 'fonts', 'settingsMode', 'tooltips', 'autoSlice', 'autoSliceBySize', 'multiBodyImport', 'cadTools', 'electricity', 'units', 'printerNozzles', 'printerExtruders', 'printerDocks', 'toolheadSkipMatching', 'handPrinters', 'bays', 'printerBays', 'printersView', 'easyTouched', 'paneSizes', 'queue', 'spoolLinks', 'presetSync', 'firstRun', 'crashReports', 'mimirShare', 'mimirRememberWithoutAsking', 'mimirMemorySync', 'mimirNotice', 'motion', 'spaceMouse', 'agreement', 'installId', 'setupPilotOff', 'noPrinter', 'pilot', 'sendChoices', 'dryMarks', 'activePresets', 'settingsTab', 'settingsSections', 'settingsPins'] as const satisfies readonly (keyof AppState)[]

// the tab remembers that setup is open (first-run.tsx notes each step), so a reload goes back to it
const setup0 = appStore.getState().setup
noteSetupOpen(setup0?.step ?? null, setup0 !== null)
appStore.subscribe((s, prev) => {
  if (s.setup !== prev.setup && (s.setup === null || prev.setup === null)) noteSetupOpen(s.setup?.step ?? null, s.setup?.step === 'welcome' || s.setup?.rerun === true)
})

// The exploded view belongs to the selection it was set for: a new selection, or a project starting to open, draws the
// parts whole again. The axis stays as picked.
appStore.subscribe((s, prev) => {
  if (s.explode.spread === 0) return
  const picked = (x: AppState) => selectedIds(x).join('\n')
  if ((s.selection !== prev.selection || s.selectedIds !== prev.selectedIds) && picked(s) !== picked(prev)) appStore.setState({ explode: { ...s.explode, spread: 0 } })
  else if (s.revealHold && !prev.revealHold) appStore.setState({ explode: { ...s.explode, spread: 0 } })
})

appStore.subscribe((s, prev) => {
  if (PERSISTED.some((k) => s[k] !== prev[k])) {
    savePrefs({
      workspace: s.workspace,
      modelModeDefault: s.modelModeDefault,
      sliceLook: s.sliceLook,
      rails: sessionRails(s.rails),
      recents: s.recents,
      appearance: s.appearance,
      sidebarFolds: s.sidebarFolds,
      showToolhead: s.showToolhead,
      showGantry: s.showGantry,
      playbackSpeed: s.playbackSpeed,
      followNozzle: s.followNozzle,
      legendOpen: s.legendOpen,
      easy: s.easy,
      goal: s.goal,
      goalBase: s.goalBase,
      printerId: s.printerId,
      scheme: s.scheme,
      lookAndFeel: s.lookAndFeel as Prefs['lookAndFeel'],
      themeFollowsSystem: s.themeFollowsSystem,
      themeIds: s.themeIds,
      userThemes: s.userThemes,
      themeCache: s.themeCache,
      fonts: s.fonts,
      settingsMode: s.settingsMode,
      tooltips: s.tooltips,
      autoSlice: s.autoSlice,
      autoSliceBySize: s.autoSliceBySize,
      multiBodyImport: s.multiBodyImport,
      cadTools: s.cadTools,
      electricity: s.electricity,
      units: s.units,
      printerNozzles: s.printerNozzles,
      printerExtruders: s.printerExtruders,
      printerDocks: s.printerDocks,
      toolheadSkipMatching: s.toolheadSkipMatching,
      handPrinters: s.handPrinters,
      bays: s.bays,
      printerBays: s.printerBays,
      printersView: s.printersView,
      easyTouched: s.easyTouched,
      queue: s.queue as Prefs['queue'],
      paneSizes: s.paneSizes,
      presetSync: s.presetSync as Prefs['presetSync'],
      spoolLinks: s.spoolLinks,
      firstRun: s.firstRun as Prefs['firstRun'],
      crashReports: s.crashReports,
      mimirShare: s.mimirShare,
      mimirRememberWithoutAsking: s.mimirRememberWithoutAsking,
      mimirMemorySync: s.mimirMemorySync,
      ...(s.mimirNotice ? { mimirNotice: s.mimirNotice } : {}),
      ...(s.motion ? { motion: s.motion } : {}),
      spaceMouse: s.spaceMouse,
      agreement: s.agreement,
      ...(s.installId ? { installId: s.installId } : {}),
      setupPilotOff: s.setupPilotOff,
      noPrinter: s.noPrinter,
      pilot: s.pilot as Prefs['pilot'],
      sendChoices: s.sendChoices as Prefs['sendChoices'],
      dryMarks: s.dryMarks,
      activePresets: s.activePresets as Prefs['activePresets'],
      settingsTab: s.settingsTab,
      settingsSections: s.settingsSections,
      settingsPins: s.settingsPins,
    })
  }
})

export function useApp<T>(select: (s: AppState) => T): T {
  return useStore(appStore, select)
}

export const set = appStore.setState

/** Toolpaths draw in the color vision palette whenever a color vision setting is on. */
export function colorblindToolpaths(s: Pick<AppState, 'appearance'> = appStore.getState()): boolean {
  return s.appearance.colorVision !== 'standard'
}
export const get = appStore.getState

// Profiling and test hook: with localStorage 'slicerx.debug' set, scripts reach the store as window.__sx from the
// first frame, before any ready mark (the viewport adds its own handle, __vp, once it starts).
try {
  if (typeof window !== 'undefined' && localStorage.getItem('slicerx.debug')) Object.assign(window, { __sx: appStore })
} catch {
  /* storage blocked */
}

let toastSeq = 0
/** A button on a toast, for example an undo. */
export interface ToastAction {
  label: string
  run: () => void
}

/**
 * Posts a toast. `close` adds a close button that `onDismiss` hears. With `persist` instead, the toast stays until it
 * is dismissed or its action runs, as a warning does: for a notice about a change out of sight that the person has to
 * see. It gets the dismiss button a warning has. `secondLine` shows the text after the first sentence on a second line
 * instead of under Details.
 */
export function toast(text: string, tone?: 'ok' | 'info' | 'warn' | 'error', action?: ToastAction, close?: { onDismiss?: () => void; persist?: boolean }, line?: { key?: string; replaces?: string; secondLine?: boolean }): void {
  const closing = !close ? {} : close.persist ? { persist: true } : { dismissible: true, ...(close.onDismiss ? { onDismiss: close.onDismiss } : {}) }
  // `key` names the line on the toast card; `replaces` takes the line with that key off the card as this one joins.
  const named = { ...(line?.key ? { key: line.key } : {}), ...(line?.replaces ? { replaces: line.replaces } : {}), ...(line?.secondLine ? { secondLine: true } : {}) }
  set({ toast: { id: ++toastSeq, text, ...(tone ? { tone } : {}), ...(action ? { action } : {}), ...closing, ...named } })
}

/**
 * An open or import says what it did: a note in the left pane under the printer card, not a toast over the view.
 * `details` is shown only under Details; `wrap` lets the line take two lines before it is cut, for a note whose point
 * would be hidden on one.
 */
export function openNote(text: string, action?: ToastAction, opts: { details?: string; wrap?: boolean } = {}): void {
  set({ openNote: { id: ++toastSeq, text, ...(action ? { action } : {}), ...(opts.details ? { details: opts.details } : {}), ...(opts.wrap ? { wrap: true } : {}) } })
}

/** The selected objects: the multi-selection when it includes the primary, else just the primary. */
export function selectedIds(s: Pick<AppState, 'selection' | 'selectedIds'> = get()): string[] {
  if (!s.selection) return []
  return s.selectedIds.includes(s.selection) ? s.selectedIds : [s.selection]
}

/** The selection with `id` added, or taken out when it was in. The primary stays unless it is the one taken out. */
export function toggledSelection(s: Pick<AppState, 'selection' | 'selectedIds'>, id: string): Pick<AppState, 'selection' | 'selectedIds' | 'towerSelected'> {
  const now = selectedIds(s)
  const next = now.includes(id) ? now.filter((x) => x !== id) : [...now, id]
  const selection = s.selection && next.includes(s.selection) ? s.selection : (next[next.length - 1] ?? null)
  return { selection, selectedIds: next, towerSelected: false }
}

/**
 * The toolpath colors after a slice: the preview's own default (defaultColorMode) unless the person picked colors and
 * the default is the same kind as last time. Orca and Bambu Studio switch the same way when a print gains or loses colors.
 */
export function colorModeAfterSlice(s: Pick<AppState, 'colorModePicked' | 'colorModeAuto'>, auto: 'tool' | 'feature'): Partial<AppState> {
  if (s.colorModePicked && (s.colorModeAuto === null || s.colorModeAuto === auto)) return { colorModeAuto: auto }
  return { colorMode: auto, colorModePicked: false, colorModeAuto: auto }
}

/** The person picks the toolpath colors; slices after this keep them (colorModePicked). */
export function pickColorMode(colorMode: ColorMode): void {
  set({ colorMode, colorModePicked: true })
}

export function setWorkspace(ws: Workspace): void {
  if (ws === 'preview') return showSliced()
  if (get().workspace !== ws) set({ workspace: ws })
}

export type SliceLook = 'solid' | 'print' | 'toolpaths'

/** Slice is showing the sliced toolpaths: the layer slider, playback and the legend are live. */
export function showsLayers(s: Pick<AppState, 'workspace' | 'modelMode' | 'sliceLook' | 'preview'> = get()): boolean {
  return s.workspace === 'prepare' && s.modelMode === 'slice' && s.sliceLook === 'toolpaths' && s.preview !== null
}

/** What opening Preview used to do: Slice, showing the toolpaths. A tool that works on the solid models (painting, brim ears, lay on face) ends, as it did on the way to Preview. */
export function showSliced(): void {
  if (['paint', 'brim', 'face'].includes(toolStore.getState().tool)) setTool('move')
  const s = get()
  if (s.workspace !== 'prepare' || s.modelMode !== 'slice' || s.sliceLook !== 'toolpaths') set({ workspace: 'prepare', modelMode: 'slice', sliceLook: 'toolpaths' })
}

/** mimir and Design both show the design; Slice shows the plate set up for printing. */
export type ModelMode = 'slice' | 'design' | 'mimir'

/** Opens the first tab in a mode, from any tab, in one step. */
export function setModelMode(mode: ModelMode): void {
  const s = get()
  if (s.workspace !== 'prepare' || s.modelMode !== mode) set({ workspace: 'prepare', modelMode: mode })
}

/** Opens Settings, on a section when given. */
export function openSettings(section?: string): void {
  set({ settingsOpen: true, settingsSection: section ?? null })
}

export function closeSettings(): void {
  set({ settingsOpen: false })
}

/**
 * The rails as they are kept between launches: without Slice's right pane, which starts shut in every session and on
 * every job open (`jobOpened`), and opens only from its edge tab or its key.
 */
export function sessionRails(rails: AppState['rails']): AppState['rails'] {
  const p = rails['preview']
  if (!p || (p.left === undefined && p.right === undefined)) return rails
  const { preview: _drop, ...rest } = rails
  return rest
}

/** Default rail state: expanded on wide windows, collapsed below 1200 px */
export function railOpen(rails: AppState['rails'], ws: Workspace, side: Side, wide: boolean): boolean {
  const chosen = rails[ws]?.[side]
  if (chosen !== undefined) return chosen
  // Slice's right pane (the objects and the slice summary) starts shut and opens only from its edge tab or its key; the
  // tab glows when something in it wants a look while it is shut (lib/right-attention.ts).
  if (ws === 'preview') return rightPaneOpenByDefault()
  return wide
}

/**
 * Browser test runs (session flag `sx-e2e`) start with the right pane open, since most of them work in its objects
 * list; `sx-right-pane` set to `shut` or `open` decides it either way.
 */
function rightPaneOpenByDefault(): boolean {
  try {
    const set = sessionStorage.getItem('sx-right-pane')
    if (set) return set === 'open'
    return sessionStorage.getItem('sx-e2e') !== null
  } catch {
    return false
  }
}

/** Opens or shuts a pane as the person asks. Slice's right pane keeps the choice until the next job opens. */
export function setRail(ws: Workspace, side: Side, open: boolean): void {
  const s = get()
  const rails = s.rails
  set({ rails: { ...rails, [ws]: { ...rails[ws], [side]: open } }, ...(ws === 'preview' ? { rightShut: open ? null : s.jobSeq } : {}) })
}

/**
 * A job opened: Slice's right pane goes back to its default, shut, so the view is clear. One the person opened stays
 * open through the job's slices until they shut it or open another job; a slice never opens it.
 */
export function jobOpened(): void {
  set((s) => ({ jobSeq: s.jobSeq + 1, rails: sessionRails(s.rails), rightShut: null }))
}

/** Any settings or plate change marks a finished slice stale instead of discarding it. */
/** The slice the screen shows: the finished one, or while a new one runs, the one before it, as stale. */
export function shownSlice(slice: SliceState): { result: SliceResult; stale: boolean; stamp?: SliceStamp } | null {
  if (slice.status === 'done') return slice
  return slice.status === 'running' && slice.last ? { result: slice.last, stale: true, ...(slice.lastStamp ? { stamp: slice.lastStamp } : {}) } : null
}

export function markStale(): void {
  const s = get().slice
  if (s.status === 'done' && !s.stale) set({ slice: { ...s, stale: true } })
}

export function pushRecent(id: string): void {
  const recents = [id, ...get().recents.filter((r) => r !== id)].slice(0, 8)
  set({ recents })
}

export function setCamera(camera: CameraView): void {
  set((s) => ({ camera, cameraSeq: s.cameraSeq + 1 }))
}
