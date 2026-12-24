// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// createViewport: owns the renderer, the scene graph and the render loop.
// Frames are rendered on demand; the GPU idles when nothing changes, and the
// loop pauses while the canvas is offscreen or the page is hidden.
import { OriginPlanes } from './originplanes'
import { FirstFrameGate } from './firstframe'
import { markRevealPlayed, PlateReveal, REVEAL_HIDDEN, revealPlayed } from './reveal'
import { crossfadeFrom, fadeOut, stillOver } from './crossfade'
import { SceneHold, type Held } from './scene-hold'
import { HostSelection } from './host-selection'
import { LoadingWisp, lightStudio } from './wisp'
import { gpuProfile } from './gpu'
import { DegradeGuard, MotionTuner } from './frame-budget'
import { FrameFence } from './gpudone'
import { boxMotion, ResizeSettle, type BoxAnimation } from './box-motion'
import type { ToolChangerSpec } from './toolchanger'
import type { PurgePlan } from './purge'
import type { HeadModel } from './heads'
import {
  BackSide,
  DoubleSide,
  FrontSide,
  BufferAttribute,
  BufferGeometry,
  Box3,
  Color,
  Matrix3,
  Matrix4,
  MeshBasicMaterial,
  Mesh,
  NoToneMapping,
  PerspectiveCamera,
  Plane,
  Raycaster,
  Scene,
  SRGBColorSpace,
  Vector2,
  Vector3,
  WebGLRenderer,
  Group,
  type Intersection,
  type Material,
  type Object3D,
} from 'three'
import type { DragAction } from './controls'
import { boxDir, boxPicks } from './box-select'
import { EdgeMarks, patchOutline, type MarkLine } from './edge-marks'
import { facePatch } from './faces'
import { Painter, type PaintHit } from './painter'
import { ScaleGizmo } from './gizmo'
import { alongAxis, arrowDir, ARROW_PX, MoveArrows, rayToSegment, type ArrowAxis } from './arrows'
import { applyToAll } from './group'
import { RingSet, angleAround, axisRingColors, pickRing, rayPlane, ringAxes, rotateAbout, snapAngle, turnVector, unit, unwrapAngle, type RingAxis, type RotateSpace } from './rings'
import { CutGizmo, CutPreview, extentAlong, movePlane, tiltAxes, type CutKeep } from './cutplane'
import { DimensionLayer, EdgePreview, OpPreviewLook, PushPreview, SketchLayer, TAG_PX, fromPlane, rayOnPlane, setSketchResolution, type DimensionMark, type FinishedSketch, type SketchCursor, type SketchScene, type V2 } from './cadtools'
import { clampScale, factorsFor, handleAxis, handleLocal, minFactorFor, nearestOnLine, pivotFor, ratioLine, ratioPivotFor, ratioPlane, ratioPoint, scaleTransform, snapScale, type HandleId, type V3 } from './scaling'
import type { ModKey } from './gizmobindings'
import { layerTopsProblems } from './layerheights'
import { FEATURE_COLORS, SCENE, resolveTheme, viewportThemeOf, type ResolvedTheme, type UiThemeLike, type ViewportTheme } from './palette'
import { summarizePreview, type PreviewSummary } from './summary'
import { CONTROL_PRESETS, buttonName, dragMayLeaveBed, modifiersOf, orbitCodeFor, moveWaitsForSlop, pressMovesModel, resolveDrag, resolveWheel, touchMoveStarted, type ControlsMap, type ControlsPresetId, type ModelMoves } from './controls'
import { SpaceDrive } from './space-drive'
import type { SpaceFrame, SpaceMouseSettings } from './spacemouse'
import { OrbitControls } from 'three/addons/controls/OrbitControls.js'
import type { PreviewBuffers } from '@slicerx/contracts'
import { BrimEars } from './brim'
import { applyExplode, type ExplodeSpec } from './explode'
import { GapLines, type GapLine } from './gaps'
import { CLEARANCE_RED_LIGHT, ClearanceZones, type ClearanceSpec } from './clearance'
import { PickRings, type PickRing } from './pick-rings'
import { GuideLines, type Guides } from './guides'
import { applyInsets, CameraRig, freeNdc, NO_INSETS, PoseWatch, reducedMotion, type Insets } from './camera'
import { BASELINE_LOOK, lookProblems, type ViewportLook } from './look'
import { cadEdgesFor, cadLook, edgeLook, isCad, MaterialCache, setEdgeResolution, setMaterialLook, setSharedBandColors, setSharedLayerTops, setSharedSceneColors, shared, sharedMaterials } from './materials'
import { buildObject, disposeObject, sharedFinal, wideEdges, type AsyncPartBuild, type ObjectEntry, type PartEntry, type SharedParts } from './model'
import { Pipeline } from './post'
import { Stage } from './stage'
import { FrameProbe, probeRequested, type ProbeStats } from './probe'
import { CompileClock, emptyStartup, markSpan, warmupWaits } from './startup'
import { MeshBuildPool } from './mesh-pool'
import { Toolpaths, warmupBuffers } from './toolpaths'
import { Strikes, type StrikeMark } from './strikes'
import { ContactBox } from './contact'
import type { GantryHit, GantrySpec } from './gantry'
import type {
  CameraState,
  CutPlaneSpec,
  PushEvent,
  PushSpec,
  EdgePreviewSpec,
  OperationPreviewShown,
  SketchEvent,
  ColorMode,
  PartStyle,
  FacePick,
  PickAllHit,
  LegendFeature,
  MarkerKind,
  PreviewExtras,
  PreviewRanges,
  PaintLayer,
  PaintSettings,
  PlateTool,
  Quality,
  RenderMode,
  DisplayStyle,
  Projection,
  ViewPreset,
  Viewport,
  ViewportEvents,
  ViewportMode,
  ViewportOptions,
  ViewportObject,
  ViewportPlate,
  ViewportStats,
  ToolpathFinish,
  PlateStyle,
  BedOutline,
  EdgeDragHook,
  EdgeDragInfo,
} from './types'

/** How long the camera takes to reach a newly opened model from the old one's framing. */
const SWAP_REFRAME_MS = 250
/**
 * A part this big (triangles) gets its creased normals and feature edges from the mesh workers, when there are some,
 * and shows its stand-in until they come. Made here, they cost about a millisecond per 800 triangles on a fast desktop
 * (two 92,000 triangle parts 0.2 s), while stand-ins for parts of 1.4 and 1.7 million triangles take 60 ms together.
 */
const ASYNC_BUILD_TRIANGLES = 20_000
/** How long a model added beside the others takes to fade in. */
const FADE_IN_MS = 220

const RING = 600
const SETTLE_FRAMES = 3
/** Field of view of the orthographic stand-in, degrees. */
const ORTHO_FOV = 1
const DEG = Math.PI / 180
const dot3 = (a: readonly number[], b: readonly number[]): number => (a[0] ?? 0) * (b[0] ?? 0) + (a[1] ?? 0) * (b[1] ?? 0) + (a[2] ?? 0) * (b[2] ?? 0)
/** The push distance in words, next to the cursor while dragging. */
const pushLabel = (d: number): string => (d < 0 ? `Cuts ${(-d).toFixed(1)} mm` : `Adds ${d.toFixed(1)} mm`)

class Ring {
  private readonly data = new Float32Array(RING)
  private n = 0
  private i = 0
  push(v: number): void {
    this.data[this.i] = v
    this.i = (this.i + 1) % RING
    this.n = Math.min(RING, this.n + 1)
  }
  values(): number[] {
    const out: number[] = []
    for (let k = 0; k < this.n; k++) out.push(this.data[(this.i - this.n + k + RING) % RING] ?? 0)
    return out
  }
  clear(): void {
    this.n = 0
    this.i = 0
  }
}

/** How long an object that left the plate stays built, for a plate switch that brings it back. */
const PARK_MS = 10_000

/** The arrays a part was built from: positions, indices and the packed exact corner normals (undefined for none). */
type BuiltArrays = [Float32Array, Uint32Array | Uint16Array, Int16Array | undefined]

/** Whether the parts are the very arrays an object was built from (identity, not contents: comparing contents of a big model would cost what a rebuild saves). */
function sameArrays(from: readonly BuiltArrays[] | undefined, parts: readonly { positions: Float32Array; indices: Uint32Array | Uint16Array; normals?: Int16Array }[]): boolean {
  return !!from && from.length === parts.length && parts.every((p, i) => from[i]![0] === p.positions && from[i]![1] === p.indices && from[i]![2] === p.normals)
}

function percentile(sorted: number[], p: number): number {
  if (sorted.length === 0) return 0
  const k = Math.min(sorted.length - 1, Math.max(0, Math.ceil(p * sorted.length) - 1))
  return sorted[k] ?? 0
}

function gpuName(r: WebGLRenderer): string {
  const gl = r.getContext()
  const ext = gl.getExtension('WEBGL_debug_renderer_info')
  if (!ext) return 'unknown'
  const v: unknown = gl.getParameter(ext.UNMASKED_RENDERER_WEBGL)
  return typeof v === 'string' ? v : 'unknown'
}

type Listener = (payload: never) => void

/** A move the app's edge hook follows (setEdgeDrag): what moves, where each object started, and the footprint now. */
interface EdgeTrack {
  ids: string[]
  starts: Map<string, number[]>
  pointerType: string
  box: { min: [number, number]; max: [number, number] }
  client: [number, number]
}

/** How far, in screen pixels, a press moves before a move becomes one the edge hook hears about. */
const EDGE_START_PX = 4

/** How far, in screen pixels, a press may move and still be a click. */
const CLICK_SLOP_PX = 5

/** The ease of a part settling back: a small overshoot, as a released spring. */
const easeBack = (t: number): number => {
  const c = 1.4
  return 1 + (c + 1) * Math.pow(t - 1, 3) + c * Math.pow(t - 1, 2)
}

interface Drag {
  entry: ObjectEntry
  /** A multi-selection dragged as one: each object's transform at the start, by id. */
  group: Map<string, number[]> | null
  kind: 'move' | 'rotate'
  start: number[]
  offset: [number, number]
  rel: { min: [number, number]; max: [number, number] }
  startX: number
  center: [number, number]
  startYaw: number
  /** Where the press was, client pixels, and its pointer type and id. */
  press: [number, number]
  pointerType: string
  pointerId: number
  /** Where the pointer is now, client pixels. */
  at: [number, number]
  /** A finger's move has gone past the tap slop and moves the model; until then the press is a tap or a hold. */
  live: boolean
  /** The edge hook's view of this move: not asked yet (undefined), declined or not a move (null), or following. */
  edge?: EdgeTrack | null
  /** What the press hit, where it prints: a press that ends as a click picks this, not what lies there afterwards. */
  hit: PickHit
}

export function createViewport(canvas: HTMLCanvasElement, opts: ViewportOptions = {}): Viewport {
  return new ViewportImpl(canvas, opts)
}

/** How far from a move arrow or a rotate ring, in screen pixels, a press still takes it: a mouse is exact, a finger is not. */
const HANDLE_REACH_PX = 7
const TOUCH_REACH_PX = 22
const handleReach = (e: { pointerType?: string }): number => (e.pointerType === 'touch' ? TOUCH_REACH_PX : HANDLE_REACH_PX)

/** How far past the model's outline, in screen pixels, a click still reaches an edge on it (Model's edge pick radius). */
const NEAR_PICK_PX = 6

/** A touch held still this long, ms, within this many pixels, opens the menu a right click would. */
const LONG_PRESS_MS = 500
const LONG_PRESS_SLOP_PX = 8
/** A mouse is steadier: a left press held for Select Other stays a hold within this many pixels. */
const HOLD_SLOP_PX = 4
/**
 * A frame that starts this long after the one before, ms, ran late: the browser may still have pointer moves queued
 * for the page, so a press does not count as held on it, for up to HOLD_LATE_FRAMES frames in a row.
 */
const LATE_FRAME_MS = 100
const HOLD_LATE_FRAMES = 4

/** A ring drag in progress (rotate tool and cut tilt): the turn so far follows the cursor around `center` on the ring's plane, or along its screen tangent when the ring was grabbed edge on. */
interface RingDrag {
  center: V3
  radius: number
  dir: V3
  from: V3
  angle: number
  edgeOn: boolean
  x0: number
  y0: number
  tangent: [number, number]
  rpx: number
}

interface PickHit {
  entry: ObjectEntry
  part: number
  /** Where the part prints (a spread part's hit mapped back): everything reported or edited uses this. */
  point: Vector3
  /** Where the ray met the part as drawn, for the camera only (the orbit pivot). */
  drawn: Vector3
  face: number
  dir: Vector3
  /** Distance from the eye along the ray, for `pickAll`. */
  depth?: number
}

/**
 * Still frames left to draw after a frame drawn with `settle` left. After motion they fade ambient occlusion back in.
 * Without AO a still frame draws the picture before it again, and a big preview on software graphics takes seconds a
 * frame, so then one follows only a moving frame drawn at reduced quality, to draw it at full quality.
 */
export function settleLeft(settle: number, moving: boolean, low: boolean, ao: boolean): number {
  if (ao) return moving ? settle : Math.max(0, settle - 1)
  return moving && low ? 1 : 0
}

/** A #rrggbb color at a quarter of its strength, for parts on a filament that is not picked out. */
export function dimHex(hex: string): string {
  const m = /^#?([0-9a-f]{6})$/i.exec(hex)
  if (!m) return hex
  const n = parseInt(m[1]!, 16)
  const q = (v: number) => Math.round(v * 0.25).toString(16).padStart(2, '0')
  return `#${q((n >> 16) & 255)}${q((n >> 8) & 255)}${q(n & 255)}`
}

/** The longest a canvas resize waits on a pane slide beside the view, ms. A slide takes 160 to 200 ms. */
const RESIZE_HOLD_MS = 1000

/** The views straight along an axis: in the CAD looks they frame the whole design (Viewport.view). */
const STRAIGHT_VIEWS: ReadonlySet<ViewPreset> = new Set<ViewPreset>(['top', 'bottom', 'front', 'back', 'left', 'right'])

class ViewportImpl implements Viewport {
  readonly canvas: HTMLCanvasElement
  private readonly renderer: WebGLRenderer
  private readonly stage: Stage
  private readonly pipeline: Pipeline
  private readonly camera: PerspectiveCamera
  private readonly controls: OrbitControls
  private readonly rig: CameraRig
  private readonly toolpaths = new Toolpaths()
  private readonly strikes = new Strikes()
  /** The region a picked strike hits, with the strike marks, and the parts it hits, outlined in the hit color. */
  private readonly contact = new ContactBox()
  private dangerIds: readonly string[] = []
  /** Show me's mark for a refused slice, on the plate: there are no toolpaths then, so `strikes` is hidden with them. */
  private readonly spot = new Strikes()
  private readonly mats = new MaterialCache()
  private readonly objects = new Map<string, ObjectEntry>()
  /** The exploded view asked for (setExplode), and the offsets it drew each object's parts at, bed mm. */
  private explode: ExplodeSpec | null = null
  private explodedAt = new Map<string, [number, number, number][]>()
  /** The edit tools on now that keep the parts where they print (holdExplode). */
  private readonly explodeHolds = new Set<string>()
  private readonly listeners = new Map<keyof ViewportEvents, Set<Listener>>()
  private readonly frameMs = new Ring()
  private readonly renderMs = new Ring()
  private readonly costMs = new Ring()

  private readonly quality: Quality
  private readonly gpu: string
  private readonly weak: boolean
  private readonly adaptive: boolean
  private readonly maxPr: number
  private readonly ro: ResizeObserver | null
  private readonly io: IntersectionObserver | null
  private readonly cleanups: (() => void)[] = []
  private mode: ViewportMode = 'prepare'
  private renderMode: RenderMode = 'studio'
  /** The look set with setLook, or null for the shipped look. */
  private lookSet: ViewportLook | null = null
  /** The filament slot picked out by setHighlightSlot, or null. */
  private highlightSlot: number | null = null
  private selection: string[] = []
  /** The host's selection while some of its objects are not built yet. */
  private readonly hostSelection = new HostSelection()
  private controlsMap: ControlsMap = CONTROL_PRESETS.slicerx
  /** 3D mouse input, moved into the camera each frame (space-drive.ts). */
  private readonly space = new SpaceDrive()
  private spaceDown = false
  private projection: Projection = 'perspective'
  private display: DisplayStyle = 'edges'
  private pickFn: (e: { clientX: number; clientY: number }) => PickHit | null = () => null
  private pickAllFn: (e: { clientX: number; clientY: number }) => PickHit[] = () => []
  /** Model's Select Other: a press or a touch held still asks for the list (`holdpick`). */
  private holdPick = false
  private faceOverlay: Mesh | null = null
  private pickFaces = false
  /** Asks face hover again at the pointer's resting spot; set with the pointer listeners. */
  private rehoverFace: (() => void) | null = null
  private pickEdges = false
  private readonly edgeMarks = new EdgeMarks()
  private edgeHoverAt = '' 
  private pickedFaces: Mesh[] = []
  private faceKey = ''
  private featureMask = 0x7fff
  private painter!: Painter
  private readonly gizmo = new ScaleGizmo()
  private scaleDrag: { entry: ObjectEntry; obj: Object3D; group: Map<string, number[]> | null; kind: HandleId; start: number[]; box: Box3; startRay: { o: V3; d: V3 }; pinAtStart: boolean; startRatioT: number | null } | null = null
  /** The frame a multi-selection scales in: the bed's own, so its box is the box round every selected object. */
  private readonly multiFrame = new Group()
  private keys = { shift: false, ctrl: false, alt: false }
  private painting: { x: number; y: number; pointerId: number } | null = null
  private layerTops: number[] | null = null
  private layerBand = true
  private summary: PreviewSummary | null = null
  private summaryFor: PreviewBuffers | null = null
  private theme: ResolvedTheme = resolveTheme()
  private faceColor: string = SCENE.selection
  private pickColor: string = SCENE.liveLayer
  private perspFov = 30
  private aoLevel = 1
  private tool: PlateTool = 'select'
  /** Which presses on a model may move it (setMovable): any, only one on a model already selected (a phone), or none. */
  private movable: ModelMoves = true
  private pr = 1
  private aoOn: boolean
  private dirty = true
  private shadowDirty = true
  private raf = 0
  private lastRenderT = 0
  private frameIdx = 0
  private frames = 0
  /** Frames left in the fade-in of full-quality effects after the camera stops. */
  private settle = 0
  private scrubbed = false
  /** What moving frames can afford, from their GPU time (frame-budget.ts). */
  private motion!: MotionTuner
  /** Turns AO off and the pixel ratio down when even small moving frames are slow, and back on when they are fast again. */
  private readonly guard = new DegradeGuard()
  private fence!: FrameFence
  private onscreen = true
  private gpuTiming = false
  private probe: FrameProbe | null = null
  private disposed = false
  private degradeEvents = { count: 0, lastAt: null as string | null }
  private previewSetAt: number | null = null
  private previewGen = 0
  private readonly firstFrame = new FirstFrameGate()
  /** The first plate reveal, while it is still to play or playing; null once done or when this view does not play it. */
  private reveal: PlateReveal | null = null
  /** This view may play the reveal at all: not turned off, and real graphics (or `always`). */
  private revealAllowed = false
  private afterFrame: (() => void) | null = null
  private cameraMoved = false
  private firstFrameMs: number | null = null
  /** How the view's start split up (stats().startup), and the clock on the compile calls until the warm-up is done. */
  private readonly startup = emptyStartup()
  private readonly compileClock = new CompileClock()
  private constructedAt = 0
  /** The part arrays each object was built from, by object id: the same arrays again keep the built object. */
  private readonly builtFrom = new Map<string, BuiltArrays[]>()
  /** Part geometry shared by the copies of one object (built from the same arrays), freed with the last copy. */
  private readonly sharedParts: SharedParts = new Map()
  /** Objects built (not kept) by setPlate since the viewport started. */
  private objectBuilds = 0
  /** The last setPlate, until the frame that draws it. */
  private plateSet: { at: number; buildMs: number; built: number; kept: number } | null = null
  /** Objects off the plate, still built, by id, until PARK_MS passes without them coming back. */
  private readonly parked = new Map<string, { entry: ObjectEntry; from: BuiltArrays[]; timer: ReturnType<typeof setTimeout> }>()
  private arrangeAnim: ((now: number) => boolean) | null = null
  /** The app's hook for moves that may leave the bed (setEdgeDrag). */
  private edgeHook: EdgeDragHook | null = null
  /** Lands a settle-back still easing (settleBack) at once. */
  private settleNow: (() => void) | null = null
  /** The view a drag zoomed out from (setDragZoom), to ease back to. */
  private dragZoomFrom: { pos: Vector3; target: Vector3 } | null = null
  private dragState: Drag | null = null
  private get drag(): Drag | null {
    return this.dragState
  }
  private set drag(d: Drag | null) {
    const was = this.dragState !== null
    this.dragState = d
    if (was !== (d !== null)) this.applyToolpathLook()
  }
  // Toolpath look: in the plate view the sliced toolpaths stand in for the models. The model under the
  // pointer turns solid at once, every model is solid while one is dragged or the slice is out of date.
  private toolpathLook = { on: false, stale: false }
  private solidId: string | null = null
  /**
   * CSS follows the pane while it moves; the buffer is sized once the box settles. A busy machine can draw no frame of
   * a slide for longer than the 100 ms wait, so a slide still running beside the view is waited out, for at most
   * RESIZE_HOLD_MS, rather than sizing the buffer for a box the slide is about to leave.
   */
  private readonly resizeSettle = new ResizeSettle(
    () => this.resize(),
    () => (typeof document !== 'undefined' && typeof document.getAnimations === 'function' ? boxMotion(this.canvas, document.getAnimations() as unknown as BoxAnimation[]) : null),
    { wait: 100, hold: RESIZE_HOLD_MS, now: () => performance.now(), frame: (run) => void requestAnimationFrame(run) },
  )
  private bufferRatio = 0
  private width = 1
  private height = 1
  private insets: Insets = NO_INSETS
  private readonly brim = new BrimEars()
  private readonly gaps = new GapLines()
  /** Print by object's clearance zones and gantry lanes on the bed. */
  private readonly clearance = new ClearanceZones()
  /** The rings round the parts a warning or a collision picked. */
  private readonly pickRings = new PickRings()
  private readonly guides = new GuideLines()
  private ghost: Toolpaths | null = null
  private probeFaces = false
  private brimDrag: { kind: 'ear'; objectId: string; index: number; moved: boolean } | { kind: 'rect'; x0: number; y0: number; mode: 'add' | 'remove'; ear: { objectId: string; index: number } | null; moved: boolean } | null = null
  private brimRectEl: HTMLDivElement | null = null
  /** Model's box select: Shift and a left drag from empty space (setBoxSelect). */
  private boxSelect = false
  private boxDrag: { x0: number; y0: number; moved: boolean } | null = null
  private boxRectEl: HTMLDivElement | null = null
  private readonly rotRings = new RingSet<RingAxis>(['x', 'y', 'z'])
  private rotSpace: RotateSpace = 'world'
  private rotDrag: (RingDrag & { entry: ObjectEntry; group: Map<string, number[]> | null; axis: RingAxis; start: number[]; shown: number; snapped: boolean }) | null = null
  private readonly moveArrows = new MoveArrows()
  private moveHandles = false
  private arrowDrag: { entry: ObjectEntry; group: Map<string, number[]> | null; axis: ArrowAxis; start: number[]; origin: [number, number, number]; t0: number; minDelta: number; delta: number; box0: { min: [number, number]; max: [number, number] }; press: [number, number]; pointerType: string; edge?: EdgeTrack | null } | null = null
  private readonly cutGizmo = new CutGizmo()
  private readonly cutRings = new RingSet<'u' | 'v'>(['u', 'v'], { u: '#ff79c6', v: '#bd93f9' })
  /** The move, rotate and scale handles and the cut plane's tilt rings, drawn over the graded frame. */
  private readonly handleGroups = [this.gizmo.group, this.moveArrows.group, this.rotRings.group, this.cutRings.group]
  private readonly cutPreview = new CutPreview()
  private cut: { entry: ObjectEntry; point: V3; normal: V3; keep: CutKeep; place: boolean } | null = null
  private cutDrag: ({ kind: 'move'; point0: V3; extent: [number, number]; t0: number | null; mmPerPx: number; x0: number; y0: number } | (RingDrag & { kind: 'tilt'; ring: 'u' | 'v'; normal0: V3 })) | null = null
  private gizmoLabel: HTMLDivElement | null = null
  // one look for every operation preview: added material tinted, removed material a ghost
  private readonly opLook = new OpPreviewLook()
  private readonly pushView = new PushPreview(this.opLook)
  private readonly edgeView = new EdgePreview(this.opLook)
  private probeHover = false
  private push: PushSpec | null = null
  private pushDrag: { started: boolean; objectId: string; partIndex: number; triangle: number; point: V3; normal: V3; d0: number; d: number; snapped: boolean; t0: number | null; mmPerPx: number; x0: number; y0: number } | null = null
  private readonly sketchLayer = new SketchLayer()
  private readonly finished = new Group()
  private finishedLayers: SketchLayer[] = []
  private finishedScenes: readonly FinishedSketch[] = []
  /** A tool takes finished sketch picks (Loft, Sweep): hover highlights one, a click reports it. */
  private sketchPicking = false
  private sketchHover: string | null = null
  // sketch tones for a light studio
  private sketchLight = false
  private section: Plane | null = null
  /** Back faces of each part in a flat, darker color: through the section cut they read as the solid's cap. */
  private sectionCaps: Mesh[] = []
  private readonly originPlanes = new OriginPlanes()
  private planeNames: HTMLDivElement[] = []
  private planeInk = { fg: '#f8f8f2', halo: '#1e1f29' }
  private sketchDrag: { handle: number } | null = null
  private readonly dims = new DimensionLayer()
  private readonly tmpRay = new Raycaster()
  /** Workers for big parts' creased normals and edges (ViewportOptions.meshWorker), or null: built on the page. */
  private readonly meshPool: MeshBuildPool | null
  /** Parts showing their stand-in while their final geometry is made, and when the first of them started. */
  private refining = 0
  private refineStart = 0

  constructor(canvas: HTMLCanvasElement, opts: ViewportOptions) {
    this.canvas = canvas
    this.meshPool = opts.meshWorker ? new MeshBuildPool(opts.meshWorker) : null
    const constructStart = performance.now()
    let renderer: WebGLRenderer
    try {
      renderer = new WebGLRenderer({ canvas, antialias: false, alpha: false, stencil: false, powerPreference: 'high-performance' })
    } catch (e) {
      throw new Error('The 3D view needs WebGL2. Turn on hardware acceleration in the browser settings, then reload.', { cause: e })
    }
    this.startup.rendererMs = performance.now() - constructStart
    markSpan('renderer', constructStart)
    this.compileClock.start(renderer.getContext())
    this.renderer = renderer
    renderer.autoClear = false
    renderer.info.autoReset = false
    renderer.outputColorSpace = SRGBColorSpace
    renderer.toneMapping = NoToneMapping
    const gpu = gpuProfile(gpuName(renderer), opts.gpuRenderer)
    this.gpu = gpu.name
    this.weak = gpu.weak
    if (gpu.software) {
      // one short line, with the reason and the fix behind Details
      const note = gpu.fromShell
        ? { message: 'The 3D view will be slow here.', details: `This computer has no graphics driver for 3D, so the view is drawn on the processor (${gpu.name}).` }
        : { message: 'The 3D view will be slow here.', details: 'Hardware acceleration looks off in this browser. Turn it on in the browser settings and reload.' }
      // Listeners attach after construction, so tell them on the next turn.
      setTimeout(() => this.emit('degrade', note), 0)
    }
    this.motion = new MotionTuner({ weak: this.weak })
    this.fence = new FrameFence(renderer.getContext() as WebGL2RenderingContext)
    this.quality = opts.quality ?? (this.weak ? 'low' : 'high')
    this.adaptive = opts.adaptive ?? true
    this.maxPr = opts.maxPixelRatio ?? (this.weak ? 1.25 : 2)
    this.aoOn = this.quality !== 'low'
    canvas.tabIndex = 0
    canvas.setAttribute('aria-label', opts.label ?? '3D view of the plate. Drag to orbit, scroll to zoom.')
    canvas.style.touchAction = 'none'

    const stageStart = performance.now()
    this.stage = new Stage(renderer, this.weak)
    const stageEnd = performance.now()
    this.startup.stageMs = stageEnd - stageStart
    markSpan('stage', stageStart, stageEnd)
    // The environment bake (the PMREM prefilter and the spherical-harmonic bake, about 50 ms on a fast GPU) runs in
    // tasks of its own after this one, so the view's setup and the bake are no longer one long main-thread task. No
    // frame is drawn before it is done (tick), and the canvas stays hidden until its first frame, so what shows is the
    // same as before: the first picture already has the environment.
    canvas.style.visibility = 'hidden'
    this.bakeSoon()
    // The reveal plays on a window's first plate, once, and again when the app asks (playReveal). Reduced motion and
    // software graphics draw the plate at once.
    this.revealAllowed = opts.reveal !== false && (opts.reveal === 'always' || !gpu.software)
    if (this.revealAllowed && !revealPlayed() && !reducedMotion()) {
      this.reveal = new PlateReveal(canvas)
      this.stage.setReveal(REVEAL_HIDDEN.trace, REVEAL_HIDDEN.gridMs, REVEAL_HIDDEN.tint)
      canvas.dataset['reveal'] = 'waiting'
    } else canvas.dataset['reveal'] = 'off'
    if (probeRequested()) this.probe = new FrameProbe(renderer)
    const pipelineStart = performance.now()
    this.pipeline = new Pipeline(renderer, this.quality)
    this.startup.pipelineMs = performance.now() - pipelineStart
    this.camera = new PerspectiveCamera(30, 1, 20, 1600)
    this.camera.position.set(260, 230, 330)
    this.controls = new OrbitControls(this.camera, canvas)
    const c = this.controls
    c.enableDamping = true
    c.dampingFactor = 0.085
    c.screenSpacePanning = true
    c.minDistance = 30
    c.maxDistance = 1500
    // Bottom view looks up at the plate, so the orbit may pass under it.
    c.maxPolarAngle = Math.PI
    this.applyControls()
    c.target.set(0, 30, 0)
    c.update()
    this.rig = new CameraRig(this.camera, this.controls)
    const pose = new PoseWatch()
    const onChange = (): void => {
      // OrbitControls also updates inside its pointer handlers, so its own return value can miss motion. It also
      // reports changes that move nothing (see PoseWatch), which must not keep the view in moving frames.
      if (!pose.moved(this.camera, c.target)) return
      this.cameraMoved = true
      this.invalidate()
    }
    const onStart = (): void => {
      this.rig.preset = null
      this.rig.move = null
    }
    c.addEventListener('change', onChange)
    c.addEventListener('start', onStart)
    this.cleanups.push(() => {
      c.removeEventListener('change', onChange)
      c.removeEventListener('start', onStart)
    })

    this.painter = new Painter(
      (id) => this.objects.get(id),
      this.stage.scene,
      () => this.invalidate(),
      (s) => this.emit('paintstroke', s),
      () => this.controlsMap.gizmo.paint,
    )
    this.painter.applyPreset()
    this.painter.onClip = () => this.applyClip()
    this.painter.onSettings = (s) => this.emit('paintsettings', { ...s, heightRangeMm: [...s.heightRangeMm] })
    this.stage.scene.add(this.gizmo.group)
    this.stage.previewRoot.add(this.toolpaths.root)
    this.toolpaths.root.add(this.strikes.root)
    this.toolpaths.root.add(this.contact.root)
    this.stage.objectsRoot.add(this.spot.root)
    this.stage.objectsRoot.add(this.brim.group)
    this.stage.objectsRoot.add(this.gaps.group)
    this.stage.objectsRoot.add(this.clearance.group)
    this.stage.bedRoot.add(this.pickRings.group)
    this.stage.objectsRoot.add(this.guides.group)
    this.stage.objectsRoot.add(this.edgeMarks.group)
    this.stage.objectsRoot.add(this.multiFrame, this.moveArrows.group, this.rotRings.group, this.cutGizmo.group, this.cutRings.group, this.pushView.group, this.edgeView.group, this.sketchLayer.group, this.finished, this.originPlanes.group, this.dims.group)
    this.stage.previewRoot.visible = false
    if (opts.controls) this.setControls(opts.controls)
    if (opts.theme) this.setTheme(opts.theme)

    this.ro = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(() => this.scheduleResize()) : null
    this.ro?.observe(canvas)
    this.io =
      typeof IntersectionObserver !== 'undefined'
        ? new IntersectionObserver((en) => {
            this.onscreen = en[0]?.isIntersecting ?? true
            this.kick()
          })
        : null
    this.io?.observe(canvas)
    const onVis = (): void => this.kick()
    document.addEventListener('visibilitychange', onVis)
    this.cleanups.push(() => document.removeEventListener('visibilitychange', onVis))
    const onLost = (e: Event): void => {
      e.preventDefault()
      this.emit('error', { message: 'The graphics context was lost. Reload the view to continue.' })
    }
    canvas.addEventListener('webglcontextlost', onLost)
    this.cleanups.push(() => canvas.removeEventListener('webglcontextlost', onLost))
    this.bindPointer()
    this.resize()
    this.view('iso')
    // The warm-up compiles the bead shaders and shows the bead for a frame; it waits until the plate's first frame is on
    // screen. The compile shares the GPU thread with the compositor: started in the very next frame, it held that first
    // frame back, and on a software renderer (seconds of compiling) the plate showed late. So it starts two frames after,
    // and on a weak or software GPU a second later still.
    // It also waits while a file opens (holdWarmup) and while a plate is set but not drawn yet: the compile holds every
    // frame until it is done, so a project opened at launch showed its model only after the warm-up, seconds late on a
    // software renderer.
    this.firstFrame.after(() => this.warmSoon())
    this.constructedAt = performance.now()
    this.startup.constructMs = this.constructedAt - constructStart
    this.startup.constructPrograms = this.compileClock.programs
    this.startup.constructCompileMs = this.compileClock.ms
    markSpan('construct', constructStart, this.constructedAt)
  }

  /** A look was applied before the environment was baked (applyLook). */
  private lookBeforeEnv = false
  /** The pending task of the environment bake, or 0. */
  private envTimer: ReturnType<typeof setTimeout> | 0 = 0

  /** Runs the next step of the environment bake in a task of its own; the last step hands the bake to the scene. */
  private bakeSoon(): void {
    this.envTimer = setTimeout(() => {
      this.envTimer = 0
      if (this.disposed) return
      const t0 = performance.now()
      const done = this.stage.bakeNext()
      const t1 = performance.now()
      this.startup.envMs = (this.startup.envMs ?? 0) + (t1 - t0)
      markSpan('env', t0, t1)
      if (!done) return this.bakeSoon()
      // A look set before the bake took the scene's environment while it was still empty: give it the baked one.
      if (this.lookBeforeEnv) setMaterialLook(this.lookSet, this.theme.scene.bgTop, this.stage.scene.environment)
      this.lookBeforeEnv = false
      this.invalidate()
    }, 0)
  }

  /** The bead warm-up: not asked for yet, waiting to start, about to start, or started (once per view). */
  private warm: 'idle' | 'due' | 'scheduled' | 'started' = 'idle'
  private warmHeld = false

  /** Something the warm-up would hold back waits (warmupWaits). */
  private warmWaits(): boolean {
    return warmupWaits({ held: this.warmHeld, plateUndrawn: this.plateSet !== null, opening: this.hold.waiting, refiningParts: this.refining })
  }

  /**
   * Starts the warm-up two frames on (a second later still on a weak GPU). It asks again when that time comes, since an
   * open can start in between; one that waits starts once the open lets go (holdWarmup), its plate is drawn, or its big
   * parts have their final geometry.
   */
  private warmSoon(): void {
    if (this.warm !== 'idle' && this.warm !== 'due') return
    if (this.disposed) return
    this.warm = 'due'
    if (this.warmWaits()) return
    this.warm = 'scheduled'
    const go = () => {
      if (this.disposed) return
      if (this.warmWaits()) {
        this.warm = 'due'
        return
      }
      this.warm = 'started'
      void this.warmPreview()
    }
    requestAnimationFrame(() =>
      requestAnimationFrame(() => {
        if (this.weak) setTimeout(go, 1000)
        else go()
      }),
    )
  }

  holdWarmup(on: boolean): void {
    this.warmHeld = on
    if (!on && this.warm === 'due') this.warmSoon()
  }

  /** Compiles the bead shaders in the background so the first real preview frame does not wait for them. */
  private async warmPreview(): Promise<void> {
    // A preview set before the first frame (a slice that finished while the view was being made, such as one run
    // behind first-run setup) compiles the shaders itself. Warming up would swap it for the warm-up bead and then clear it.
    if (this.toolpaths.segmentCount > 0) return this.compileClock.stop()
    const gen = this.previewGen
    const root = this.stage.previewRoot
    const warmStart = performance.now()
    const clock = this.compileClock
    const [ms0, programs0] = [clock.ms, clock.programs]
    this.toolpaths.set(warmupBuffers())
    this.toolpaths.warmNozzle(true)
    root.visible = true
    // Compiled for the pipeline's own target, as every frame draws: the canvas would give the sRGB output variant of
    // each program, which no frame uses, and the first preview frame would compile the linear ones all over again.
    // compileAsync builds the programs in the call, so the target goes back at once.
    const target = this.renderer.getRenderTarget()
    this.renderer.setRenderTarget(this.pipeline.main)
    const compiled = this.renderer.compileAsync(this.stage.scene, this.camera)
    this.renderer.setRenderTarget(target)
    await compiled.catch(() => {
      // Best effort: if it fails, the first real preview frame compiles the shaders instead.
    })
    if (this.disposed) return clock.stop()
    // One frame with the warm-up bead and a shadow update also builds the shadow-pass program.
    this.shadowDirty = true
    this.afterFrame = () => {
      root.visible = this.pathsShown()
      if (this.previewGen === gen) {
        this.toolpaths.warmNozzle(false)
        this.toolpaths.set(null)
      }
      this.shadowDirty = true
      this.startup.warmMs = performance.now() - warmStart
      this.startup.warmPrograms = clock.programs - programs0
      this.startup.warmCompileMs = clock.ms - ms0
      clock.stop()
      markSpan('warm', warmStart)
    }
    this.invalidate()
  }

  // ---------- events ----------

  on<E extends keyof ViewportEvents>(event: E, cb: (payload: ViewportEvents[E]) => void): () => void {
    let set = this.listeners.get(event)
    if (!set) {
      set = new Set()
      this.listeners.set(event, set)
    }
    const l = cb as Listener
    set.add(l)
    return () => set.delete(l)
  }

  private emit<E extends keyof ViewportEvents>(event: E, payload: ViewportEvents[E]): void {
    if (event === 'degrade') this.degradeEvents = { count: this.degradeEvents.count + 1, lastAt: new Date().toISOString() }
    const set = this.listeners.get(event)
    if (!set) return
    for (const l of set) (l as (p: ViewportEvents[E]) => void)(payload)
  }

  // ---------- loop ----------

  invalidate(): void {
    this.dirty = true
    this.kick()
  }

  private canRun(): boolean {
    return !this.disposed && this.onscreen && !(typeof document !== 'undefined' && document.hidden)
  }

  private kick(): void {
    if (this.raf || !this.canRun()) return
    this.raf = requestAnimationFrame(this.tick)
  }

  private readonly tick = (now: number): void => {
    this.raf = 0
    // Before the environment is baked nothing draws; the bake's last step asks for the frame (bakeSoon).
    if (!this.canRun() || !this.stage.envReady) {
      this.lastRenderT = 0
      return
    }
    // A camera on its way to a view (a preset, a fit, the reframe after a plate swap) is a short transition, drawn at
    // full quality like a still frame; only motion a person drives follows the motion budget.
    let transition = this.rig.step(now)
    // A 3D mouse moves the camera every frame it is pushed, like a drag a person holds.
    if (this.stepSpaceMouse(now)) transition = false
    let moving = transition || this.cameraMoved
    this.cameraMoved = false
    // Real motion from the update comes back through the change event, which ignores changes that move nothing.
    this.controls.update()
    if (this.cameraMoved) {
      moving = true
      this.cameraMoved = false
    }
    if (this.arrangeAnim && this.arrangeAnim(now)) {
      moving = true
      transition = true
    }
    // Scrubbing layers or moves redraws like orbiting: cheap frames while it changes, full quality once it stops.
    const camMoving = moving
    if (this.scrubbed) {
      this.scrubbed = false
      moving = true
    }
    const revealing = this.stepReveal(now)
    if (revealing) this.dirty = true
    const fading = this.stepFade(now)
    if (fading) this.dirty = true
    if (moving) {
      this.dirty = true
      this.settle = SETTLE_FRAMES
    } else if (this.settle > 0) this.dirty = true
    if (this.dirty) {
      this.dirty = false
      // Moving frames are drawn like still frames while the GPU has room for it (frame-budget.ts). A GPU that has not
      // drops MSAA and AO from them, then draws them smaller; once the camera stops, full quality returns and AO fades
      // in. Transitions are drawn at full quality throughout.
      const level = this.motion.level
      // the first frame of a new preview while the view moves stays cheap: it is the slice's time to first picture
      const low = moving && !transition && (!level.full || this.previewSetAt !== null)
      if (low) {
        // Fade AO out over a few frames instead of cutting it, so starting to orbit does not pop the plate and shadows.
        this.aoLevel = Math.max(0, this.aoLevel - 0.34)
      } else this.aoLevel = this.aoOn ? Math.min(1, this.aoLevel + 1 / SETTLE_FRAMES) : 1
      const aoMix = this.aoLevel
      if (low) this.pipeline.motionScale = level.scale
      const programs = this.compileClock.programs
      const t0 = performance.now()
      this.renderFrame(aoMix, low)
      this.settle = settleLeft(this.settle, moving, low, this.aoOn)
      // Only frames a person moves are timed: reveal frames and transitions are animations over a view, and a frame that
      // compiled shaders says nothing about the next one.
      if (moving && !transition && !revealing && !this.gpuTiming && programs === this.compileClock.programs) this.timeFrame(t0, low ? level.scale : 1)
      if (this.lastRenderT && !revealing) this.frameMs.push(now - this.lastRenderT)
      this.lastRenderT = now
      if (camMoving) this.emit('camera', { preset: this.rig.preset })
    } else {
      this.lastRenderT = 0
    }
    // Through kick, never a bare requestAnimationFrame: a listener that invalidated during this tick has already
    // queued the next one, and a second request would start a second loop that renders every frame again.
    // A reveal still waiting on the plate's first frame needs the tick after it to start. A fade-in needs every frame to
    // its end: drawing clears dirty, and a still view asks for no frame after it.
    const revealNext = revealing || (this.reveal !== null && !this.reveal.started && this.veil === null && !this.hold.waiting)
    if (moving || this.dirty || this.rig.move || this.arrangeAnim || revealNext || fading || this.space.active) this.kick()
  }

  // ---------- 3D mouse ----------

  /** The 3D mouse settings: on or off, speed, inverted axes and dominant axis mode (spacemouse.ts). */
  setSpaceMouse(settings: Partial<SpaceMouseSettings>): void {
    this.space.set(settings)
  }

  getSpaceMouse(): SpaceMouseSettings {
    return this.space.settings
  }

  /**
   * The device's latest six axes, in raw counts, from each of its motion reports (parseSpaceReport). The camera moves
   * on the next frames for as long as the cap stays pushed.
   */
  spaceMouseInput(frame: SpaceFrame): void {
    if (this.space.input(frame, performance.now())) this.kick()
  }

  /**
   * One frame of 3D mouse motion. Orbits turn around the orbit center the look's controls use (the selection when they
   * orbit it). With reduced motion the view follows the cap with no smoothing. True when the camera moved.
   */
  private stepSpaceMouse(now: number): boolean {
    if (this.cameraHeld) {
      this.space.stop()
      return false
    }
    const moved = this.space.step(now, this.rig, {
      heightPx: this.canvas.clientHeight,
      reduced: reducedMotion(),
      pivot: () => this.orbitPivot(),
    })
    if (moved) this.cameraMoved = true
    return moved
  }

  /**
   * Plays the reveal again from the start: Model's first open in a session, or a job opened while Model shows. False
   * when this view does not play it (turned off, software graphics, reduced motion).
   */
  playReveal(): boolean {
    if (!this.revealAllowed || reducedMotion()) return false
    this.reveal?.finish()
    this.reveal = new PlateReveal(this.canvas)
    this.stage.setReveal(REVEAL_HIDDEN.trace, REVEAL_HIDDEN.gridMs, REVEAL_HIDDEN.tint)
    this.canvas.dataset['reveal'] = 'waiting'
    this.invalidate()
    return true
  }

  /** Ends a reveal still to play or playing on the settled plate, and keeps it from playing again in this window. */
  private skipReveal(): void {
    markRevealPlayed()
    if (!this.reveal) return
    this.reveal.finish(this.setRevealPlate)
    this.reveal = null
    this.canvas.dataset['reveal'] = 'done'
  }

  /** Advances the reveal; true while it wants frames. It starts once the plate has drawn, and never while a hold waits. */
  private stepReveal(now: number): boolean {
    const r = this.reveal
    if (!r || this.frames === 0 || this.veil !== null || this.hold.waiting) return false
    // On Model's ground the outline traces the bed's footprint and fades once the grid is down (stage.ts).
    if (r.step(now, this.camera, this.stage.bed.widthMm / 2, this.stage.bed.depthMm / 2, this.theme.scene.selection, this.setRevealPlate)) {
      if (this.canvas.dataset['reveal'] !== 'playing') this.canvas.dataset['reveal'] = 'playing'
      return true
    }
    this.reveal = null
    this.canvas.dataset['reveal'] = 'done'
    return false
  }

  /** The loading wisp on the plate edge, while it runs or fades. */

  private wisp: LoadingWisp | null = null

  setLoadingWisp(on: boolean): void {
    if (on) {
      this.wisp ??= new LoadingWisp(this.canvas, () => ({ camera: this.camera, hx: this.stage.bed.widthMm / 2, hy: this.stage.bed.depthMm / 2, accent: this.theme.scene.selection, still: reducedMotion(), light: lightStudio(this.theme.scene.bgTop) }))
      this.wisp.start()
    } else this.wisp?.stop()
  }

  private readonly setRevealPlate = (trace: number, gridMs: number, tint: number): void => this.stage.setReveal(trace, gridMs, tint)

  /**
   * Times a moving frame on the GPU, from `t0` when its drawing started until the GPU finished it (frame-budget.ts), and
   * tunes quality with it. The time between animation frames is not used: it also counts the page's own work (opening a
   * project, building meshes), which says nothing about the GPU.
   */
  private timeFrame(t0: number, scale: number): void {
    const pr = this.pr
    this.fence.time(t0, (ms) => {
      if (this.disposed) return
      if (this.motion.sample(ms)) this.invalidate()
      if (!this.adaptive) return
      const full = Math.min(typeof devicePixelRatio === 'number' ? devicePixelRatio : 1, this.maxPr)
      // pixels the full pixel ratio draws over the pixels this frame drew
      const areaRatio = (full / pr) ** 2 / (scale * scale)
      const step = this.guard.sample(ms, this.motion.atFloor, areaRatio)
      if (step === 'degrade') this.degrade()
      else if (step === 'recover') this.recover()
    })
  }

  private degrade(): void {
    if (!this.aoOn && this.pr <= 1) return
    this.aoOn = false
    if (this.pr > 1) {
      this.pr = 1
      this.resize()
    }
    this.emit('degrade', { message: 'Ambient occlusion paused to keep the view smooth on this GPU.' })
  }

  /** Back to full quality after degrade(), once frames show the GPU has room again. */
  private recover(): void {
    this.aoOn = this.quality !== 'low'
    const full = Math.min(typeof devicePixelRatio === 'number' ? devicePixelRatio : 1, this.maxPr)
    if (this.pr !== full) {
      this.pr = full
      this.resize()
    }
    this.invalidate()
  }

  /** The origin planes' names as page text over the canvas, with a halo of the background, so nothing draws over them. */
  private placePlaneNames(): void {
    const names = this.originPlanes.names()
    if (typeof document === 'undefined' || (!names.length && !this.planeNames.length)) return
    const rect = this.canvas.getBoundingClientRect()
    const { fg, halo } = this.planeInk
    // a name whose corner is behind the model fades out, as the brim's ears do
    const meshes: Mesh[] = []
    for (const o of this.objects.values()) for (const p of o.parts) meshes.push(p.mesh)
    const cam = this.camera.getWorldPosition(new Vector3())
    const rc = new Raycaster()
    const seen = (pt: Vector3): boolean => {
      if (!meshes.length) return true
      const dir = pt.clone().sub(cam)
      const dist = dir.length()
      rc.set(cam, dir.normalize())
      rc.far = dist
      const h = rc.intersectObjects(meshes, false)[0]
      return !h || h.distance > dist - 0.4
    }
    const ring = ([[1, 0], [-1, 0], [0, 1], [0, -1], [1, 1], [-1, 1], [1, -1], [-1, -1]] as const).map(([x, y]) => `${x * 1.5}px ${y * 1.5}px 1px ${halo}`).join(',')
    names.forEach(({ name, at }, i) => {
      let el = this.planeNames[i]
      if (!el) {
        el = document.createElement('div')
        el.className = 'vp-plane-name'
        el.style.cssText = 'position:fixed;pointer-events:none;z-index:5;transform:translate(-50%,-50%);font:600 12px/1 system-ui,sans-serif;letter-spacing:0.02em;transition:opacity 120ms'
        document.body.appendChild(el)
        this.planeNames[i] = el
      }
      const v = at.clone().project(this.camera)
      const x = rect.left + ((v.x + 1) / 2) * rect.width
      const y = rect.top + ((1 - v.y) / 2) * rect.height
      el.textContent = name
      el.style.color = fg
      el.style.textShadow = ring
      el.style.left = `${x}px`
      el.style.top = `${y}px`
      el.style.display = v.z < 1 && x > rect.left && x < rect.right && y > rect.top && y < rect.bottom ? 'block' : 'none'
      el.style.opacity = seen(at) ? '1' : '0'
      el.dataset['plane'] = name.toLowerCase()
    })
    for (let i = names.length; i < this.planeNames.length; i++) this.planeNames[i]!.style.display = 'none'
  }

  private renderFrame(aoMix: number, moving: boolean): void {
    const t0 = performance.now()
    this.placePlaneNames()
    const first = this.frames === 0
    const compile0 = first ? [this.compileClock.ms, this.compileClock.programs] : null
    this.edgeMarks.refresh((p) => this.mmPerPx(p))
    if (this.edgeMarks.march(t0, !reducedMotion(), (p) => this.mmPerPx(p))) this.invalidate()
    this.probe?.begin()
    this.renderer.info.reset()
    const bed = this.stage.bed
    this.rig.fitClip(Math.max(bed.widthMm, bed.depthMm, bed.heightMm * 0.6))
    // the veil's frame draws no scene, so the shadow it owes waits for the first frame that does
    const veilFrame = this.veil === 'due'
    if (this.shadowDirty && !veilFrame) {
      this.renderer.shadowMap.needsUpdate = true
      this.shadowDirty = false
    }
    const outline: Object3D[] = []
    if (this.mode === 'prepare' && !veilFrame) {
      for (const id of this.selection) {
        const o = this.objects.get(id)
        if (o) outline.push(o.group)
      }
    }
    // The parts a picked collision hits, outlined in the hit color, in Slice whether they are drawn solid or as toolpaths.
    const danger: Object3D[] = []
    if (!veilFrame) {
      for (const id of this.dangerIds) {
        const o = this.objects.get(id)
        if (o) danger.push(o.group)
      }
    }
    if (this.pathsShown()) {
      // the paths are in machine coordinates, which setPreviewOrigin shifts onto the bed
      const cam = this.camera.position.clone().applyMatrix4(this.stage.bedRoot.matrixWorld.clone().invert()).sub(this.stage.previewRoot.position)
      this.toolpaths.setView(cam, this.pipeline.size.height)
      this.ghost?.setView(cam, this.pipeline.size.height)
    }
    this.stage.updateZoneLabels(this.camera, this.pipeline.size.height / this.pipeline.size.pixelRatio)
    this.painter.sync()
    this.gaps.follow((id) => this.objects.get(id)?.group.matrix)
    this.clearance.follow((id) => this.objects.get(id)?.group.matrix)
    this.pickRings.follow((id) => this.objects.get(id)?.group.matrix)
    this.updateGizmo()
    // Only while their tool is on: the rings follow the selection, the cut gizmo its plane.
    if (this.tool === 'rotate' || this.rotRings.visible) this.updateRings()
    if (this.tool === 'move' || this.moveArrows.visible) this.updateArrows()
    if (this.cut || this.cutGizmo.group.visible) this.updateCutGizmo()
    this.dims.fit(this.camera.fov, this.height)
    this.sketchLayer.fit(this.camera.fov, this.height)
    for (const l of this.finishedLayers) l.fit(this.camera.fov, this.height)
    const ao = this.aoOn && aoMix > 0 && this.display !== 'wireframe' && !(this.mode === 'prepare' && this.renderMode === 'xray')
    const firstPreviewFrame = this.previewSetAt !== null && this.pathsShown()
    this.stage.bakePendingContact()
    this.stage.placeViewLights(this.camera)
    // the handles draw over the finished picture, so their contrast colors reach the screen untouched by the grade
    this.pipeline.render(veilFrame ? this.veilScene : this.stage.scene, this.camera, { ao, aoMix, fast: moving, outline, danger, silhouette: isCad(this.renderMode) && this.mode === 'prepare', frameIndex: this.frameIdx++, overlay: veilFrame ? [] : this.handleGroups })
    // the new decor holds its programs now, so what it replaced can go without them being compiled again
    this.stage.releaseRetired()
    // the bare backdrop is in the drawing buffer now: it stays over the view as a still, and the scene draws beneath
    if (veilFrame) {
      this.veil = stillOver(this.canvas)
      this.dirty = true
    }
    const swap = this.hold.takeSwap()
    if (swap) {
      // the old scene is in the drawing buffer now: copy it over the view, then swap the new one in beneath
      crossfadeFrom(this.canvas, reducedMotion())
      this.applyHeld(swap)
      this.dirty = true
    }
    this.probe?.end()
    // Timer queries are not used for this: on ANGLE's Metal backend they span queued work and read high.
    if (this.gpuTiming) this.pipeline.waitForGpu()
    else if (firstPreviewFrame && this.previewSetAt !== null) {
      // the first frame with toolpaths counts until the GPU has drawn it, found with a fence so the page keeps
      // running: a readback here held software WebGL's main thread for the whole draw, many seconds on a big preview
      const at = this.previewSetAt
      const gen = this.previewGen
      void this.pipeline.gpuDone().then((done) => {
        if (gen === this.previewGen) this.firstFrameMs = done - at
      })
    }
    const t1 = performance.now()
    this.renderMs.push(t1 - t0)
    if (this.gpuTiming) this.costMs.push(t1 - t0)
    this.frames++
    if (compile0) {
      const s = this.startup
      s.waitMs = t0 - this.constructedAt
      s.firstFrameMs = t1 - t0
      s.firstFrameCompileMs = this.compileClock.ms - compile0[0]!
      s.firstFramePrograms = this.compileClock.programs - compile0[1]!
      markSpan('wait', this.constructedAt, t0)
      markSpan('first-frame', t0, t1)
      // shown with its first picture, in the same frame
      this.canvas.style.visibility = ''
    }
    this.firstFrame.frame()
    if (this.afterFrame) {
      const f = this.afterFrame
      this.afterFrame = null
      f()
      this.invalidate()
    }
    if (this.previewSetAt !== null && this.pathsShown()) {
      if (this.gpuTiming) this.firstFrameMs = t1 - this.previewSetAt
      this.previewSetAt = null
    }
    if (this.plateSet) {
      const p = this.plateSet
      this.plateSet = null
      this.emit('platedrawn', { buildMs: p.buildMs, drawMs: t1 - p.at, frameMs: t1 - t0, built: p.built, kept: p.kept })
      if (this.warm === 'due') this.warmSoon()
    }
  }

  private scheduleResize(): void {
    if (this.disposed) return
    this.resizeSettle.schedule()
  }

  private resize(): void {
    if (this.disposed) return
    const w = Math.max(1, this.canvas.clientWidth)
    const h = Math.max(1, this.canvas.clientHeight)
    const dpr = typeof devicePixelRatio === 'number' ? devicePixelRatio : 1
    // a view stepped down by degrade() stays at 1 until recover(); any other follows the screen
    if (!this.guard.degraded) this.pr = Math.min(dpr, this.maxPr)
    if (w === this.width && h === this.height && this.pr === this.bufferRatio) return
    this.width = w
    this.height = h
    this.bufferRatio = this.pr
    // Set all three together: setPixelRatio also resets the drawing buffer.
    this.renderer.setDrawingBufferSize(w, h, this.pr)
    this.pipeline.setSize(w, h, this.pr)
    setEdgeResolution(w * this.pr, h * this.pr)
    setSketchResolution(w * this.pr, h * this.pr)
    this.contact.setResolution(w * this.pr, h * this.pr, this.pr)
    this.camera.aspect = w / h
    this.applyInset()
    shared.gmin.value = this.pr >= 1.5 ? 6.5 : 4
    // Sizing the canvas clears it. Draw immediately so the new buffer is never presented blank.
    if (this.frames > 0 && this.canRun()) this.renderFrame(this.aoLevel, false)
    this.invalidate()
  }

  /** Reserves the bottom `px` of the view for an overlay: the picture shifts up and views frame the model above it. */
  setBottomInset(px: number): void {
    this.setInsets({ ...this.insets, bottom: px })
  }

  /**
   * Reserves the sides of the view that overlays cover (pixels): the picture centers in what is left and
   * views frame the model inside it. A camera still on a view preset frames again for the new free area.
   */
  setInsets(next: Insets): void {
    const r = (n: number) => Math.max(0, Math.round(n))
    const v = { left: r(next.left), right: r(next.right), top: r(next.top), bottom: r(next.bottom) }
    const old = this.insets
    if (v.left === old.left && v.right === old.right && v.top === old.top && v.bottom === old.bottom) return
    this.insets = v
    this.applyInset()
    if (this.rig.preset) this.view(this.rig.preset)
    this.invalidate()
  }

  private applyInset(): void {
    this.rig.free = applyInsets(this.camera, this.width, this.height, this.insets)
    this.rig.freeNdc = freeNdc(this.width, this.height, this.insets)
  }

  // ---------- modes ----------

  setMode(mode: ViewportMode): void {
    if (mode === this.mode) return
    this.mode = mode
    const pv = mode === 'preview'
    this.stage.objectsRoot.visible = !pv
    this.stage.previewRoot.visible = pv
    this.stage.setContactVisible(!pv && this.renderMode !== 'xray')
    this.shadowDirty = true
    this.applyToolpathLook()
    this.invalidate()
  }

  setToolpathLook(on: boolean, stale = false): void {
    if (on === this.toolpathLook.on && stale === this.toolpathLook.stale) return
    this.toolpathLook = { on, stale }
    this.applyToolpathLook()
  }

  /** The toolpaths are on screen: in Preview, or in the plate view with the toolpath look. */
  private pathsShown(): boolean {
    // Tools that work on the model's surface (painting, brim ears, lay on face, the modeling tools' picks) need it solid.
    const surface = this.tool === 'paint' || this.tool === 'brim' || this.tool === 'face' || this.tool === 'probe'
    return this.mode === 'preview' || (this.toolpathLook.on && !this.toolpathLook.stale && this.dragState === null && !surface)
  }

  private applyToolpathLook(): void {
    if (this.mode !== 'prepare') return
    const paths = this.pathsShown()
    this.stage.previewRoot.visible = paths
    this.stage.objectsRoot.visible = true
    for (const o of this.objects.values()) o.group.visible = !paths || o.id === this.solidId
    this.stage.setContactVisible(!paths && this.renderMode !== 'xray')
    this.shadowDirty = true
    this.invalidate()
  }

  /** The model under the pointer, for the toolpath look: solid the moment the pointer is over it, toolpaths again when it leaves. */
  private hoverSolid(id: string | null): void {
    // A lowered layer slider means someone is reading the toolpaths: the model under the pointer stays toolpaths.
    if (this.toolpaths.narrowed()) id = null
    if (!this.toolpathLook.on || id === this.solidId) return
    this.solidId = id
    this.applyToolpathLook()
  }

  setRenderMode(mode: RenderMode): void {
    this.renderMode = mode
    this.applyMaterials()
  }

  private applyMaterials(): void {
    this.cutPreview.detach()
    const x = this.renderMode === 'xray'
    const wire = this.display === 'wireframe'
    const sh = sharedMaterials()
    for (const o of this.objects.values()) {
      for (const p of o.parts) {
        const m = this.mats.get(this.renderMode, { color: this.partColor(p), finish: p.finish })
        // Clay and overhang materials are shared by every viewport on the page, so a page has one display style for them.
        ;(m as Material & { wireframe?: boolean }).wireframe = wire
        p.mesh.material = m
        p.mesh.castShadow = !x && !wire
        p.mesh.receiveShadow = !x && !wire
        p.mesh.renderOrder = x ? 2 : 0
        const e = edgeLook(this.renderMode, this.display)
        // the CAD look draws its edges wide; the thin lines stay for the other looks
        const wide = e.edge === 'cad' && e.visible
        // a part too dark for the CAD look's dark edges takes light ones
        const cadEdges = cadEdgesFor(this.renderMode, this.partColor(p))
        p.edges.material = e.edge === 'xray' ? sh.edgeXray : e.edge === 'cad' ? cadEdges.thin : sh.edgeDark
        p.edges.visible = e.visible && !wide
        if (wide) {
          const w = wideEdges(p, cadEdges.wide)
          w.material = cadEdges.wide
          w.visible = true
        }
        else if (p.wide) p.wide.visible = false
      }
    }
    // parts still fading in keep their stand-in materials through a re-apply (a plate update while they fade)
    for (const f of this.fade?.parts ?? []) {
      f.p.mesh.material = f.mesh
      f.p.edges.material = f.edges
      if (f.wide && f.p.wide) f.p.wide.material = f.wide as typeof f.p.wide.material
    }
    this.stage.setContactVisible(!x && this.mode === 'prepare')
    this.shadowDirty = true
    this.applyClip()
    this.syncCutPreview()
  }

  /** Puts the painter's clipping plane on the models' materials (nothing when it is off). */
  private applyClip(): void {
    const plane = this.section ?? this.painter?.clipPlane() ?? null
    this.renderer.localClippingEnabled = true
    const set = (m: Material | Material[]): void => {
      for (const mat of Array.isArray(m) ? m : [m]) {
        const had = (mat.clippingPlanes?.length ?? 0) > 0
        mat.clippingPlanes = plane ? [plane] : null
        if (had !== !!plane) mat.needsUpdate = true
      }
    }
    for (const o of this.objects.values()) {
      // The model being cut carries the cut's own clipping planes.
      if (o === this.cutPreview.entry) continue
      for (const p of o.parts) {
        set(p.mesh.material)
        set(p.edges.material)
        if (p.wide) set(p.wide.material)
      }
    }
    this.syncSectionCaps()
    this.invalidate()
  }

  private syncSectionCaps(): void {
    for (const c of this.sectionCaps) {
      c.removeFromParent()
      ;(c.material as Material).dispose()
    }
    this.sectionCaps = []
    const plane = this.section
    if (!plane) return
    for (const o of this.objects.values()) {
      if (o === this.cutPreview.entry) continue
      for (const p of o.parts) {
        const base = (Array.isArray(p.mesh.material) ? p.mesh.material[0] : p.mesh.material) as Material & { color?: Color }
        const color = base?.color ? base.color.clone().multiplyScalar(0.55) : new Color(0x666666)
        const cap = new Mesh(p.mesh.geometry, new MeshBasicMaterial({ color, side: BackSide, clippingPlanes: [plane] }))
        cap.raycast = () => {}
        p.mesh.add(cap)
        this.sectionCaps.push(cap)
      }
    }
  }

  setDisplayStyle(style: DisplayStyle): void {
    if (style === this.display) return
    this.display = style
    this.applyMaterials()
  }

  setOverhangAngle(deg: number): void {
    shared.overhangDeg.value = Math.max(0, Math.min(89, deg))
    this.invalidate()
  }

  setLayerHeights(tops: ArrayLike<number> | null, opts: { band?: boolean } = {}): void {
    if (tops) {
      const problems = layerTopsProblems(tops)
      if (problems.length) throw new Error(`Invalid layer heights: ${problems.join('; ')}`)
    }
    this.layerTops = tops ? Array.from(tops) : null
    this.layerBand = opts.band ?? this.layerBand
    setSharedLayerTops(this.layerTops, this.layerBand)
    this.shadowDirty = true
    this.invalidate()
  }

  setLayerHeightBand(on: boolean): void {
    this.layerBand = on
    setSharedLayerTops(this.layerTops, on)
    this.invalidate()
  }

  setPrintLook(on: boolean, layerHeightMm = 0.2): void {
    shared.lines.value = on ? 1 : 0
    shared.layerH.value = Math.max(0.02, layerHeightMm)
    this.invalidate()
  }

  // ---------- plate ----------

  /**
   * Holds the scene on screen while a newly opened model replaces it: an empty plate and a cleared preview wait, and
   * the first plate with objects swaps in under a short crossfade. Off lets anything waiting through at once.
   */
  holdScene(on: boolean): void {
    if (on) {
      this.hold.hold()
      return
    }
    const h = this.hold.release()
    if (h) this.applyHeld(h)
    this.unveil()
  }

  /**
   * Holds the view while a project opens, until the open lets go. A view with a model on screen keeps it, and the
   * plates given meanwhile wait. A view with none draws only its backdrop (so neither a default bed nor a half-placed
   * plate shows) and takes the plates behind it, framing and building them as they come. Off shows the last plate on
   * the next frame, under the crossfade, bed and models together: the plate reveal (an outline traced over an empty
   * view) does not play for it.
   */
  holdOpen(on: boolean): void {
    if (on) {
      if (this.objects.size === 0 && !this.hold.waiting) this.veil ??= 'due'
      else this.hold.hold(true)
      this.invalidate()
      return
    }
    this.skipReveal()
    if (this.hold.swapOnRelease()) this.invalidate()
    else this.unveil()
  }

  /**
   * While an open holds a view that had no model on it (holdOpen): 'due' until a frame of the bare backdrop is drawn,
   * then that frame as a still over the view, which goes on drawing beneath it (its shaders compile, its plate frames)
   * until the still fades out.
   */
  private veil: 'due' | HTMLCanvasElement | null = null
  private readonly veilScene = new Scene()

  private unveil(): void {
    const v = this.veil
    if (v === null) return
    this.veil = null
    if (v !== 'due') fadeOut(v, reducedMotion())
    this.invalidate()
  }

  private readonly hold = new SceneHold<ViewportPlate, PreviewBuffers>()

  private swapping = false

  private applyHeld(h: Held<ViewportPlate, PreviewBuffers>): void {
    this.swapping = true
    try {
      if (h.preview !== undefined) this.setPreview(h.preview)
      if (h.plate) this.setPlate(...h.plate)
    } finally {
      this.swapping = false
    }
  }

  drawnObjects(): string[] {
    return [...this.objects.keys()]
  }

  selectedObjects(): string[] {
    return [...this.selection]
  }

  setPlate(plate: ViewportPlate, opts: { keepCamera?: boolean } = {}): void {
    if (!this.swapping) {
      const at = this.hold.plate(plate, opts)
      if (at === 'held') return
      if (at === 'swap') {
        // the new model is here: the next frame still shows the old scene, copied over the view, then this swaps in
        this.invalidate()
        return
      }
    }
    const t0 = performance.now()
    const bedWas = new Vector3().setFromMatrixPosition(this.stage.bedMatrix())
    this.stage.setBed(plate.bed, plate.surfaceLabel)
    // a kept camera stays on the same spot of a bed of another size (another printer), so the parts stay in view
    if (opts.keepCamera || this.cameraHeld) this.rig.followBed(new Vector3().setFromMatrixPosition(this.stage.bedMatrix()).sub(bedWas))
    this.stage.setNozzleZones(plate.zones ?? [])
    if (plate.excluded) this.stage.setExcludedAreas(plate.excluded)
    this.hoverFace(null)
    this.cutPreview.detach()
    // An object that comes back with the same id and the very same arrays for every part keeps what was built for
    // it (the GPU buffers, normals and edges, the costly part for a big model); only its name, place and colors follow.
    // A new plate payload for a change elsewhere (the bed, the slot colors, the printer) then costs no rebuild.
    const before = new Map(this.objects)
    this.objects.clear()
    const sh = sharedMaterials()
    let built = 0
    let kept = 0
    // objects built new in this call, for the fade-in of a model added to a plate that already had some
    const added: string[] = []
    let replaced = false
    const hadAny = before.size > 0
    for (const obj of plate.objects) {
      if (this.objects.has(obj.id)) continue
      const parked = before.has(obj.id) ? undefined : this.parked.get(obj.id)
      const old = before.get(obj.id) ?? parked?.entry
      if (old && sameArrays(parked ? parked.from : this.builtFrom.get(obj.id), obj.parts)) {
        before.delete(obj.id)
        if (parked) {
          clearTimeout(parked.timer)
          this.parked.delete(obj.id)
          this.builtFrom.set(obj.id, parked.from)
          this.stage.objectsRoot.add(old.group)
        }
        old.name = obj.name
        old.group.name = obj.name
        old.group.matrix.fromArray(obj.transform)
        old.group.matrixWorldNeedsUpdate = true
        // a loop, not a callback: a callback would hold `old` in this block's scope, which the material callback
        // below shares, and a new build would keep the one it replaces alive through it
        for (const [i, p] of obj.parts.entries()) {
          const e = old.parts[i]!
          e.color = p.color
          e.finish = p.finish ?? 'basic'
          if (p.slot === undefined) delete e.slot
          else e.slot = p.slot
        }
        this.objects.set(obj.id, old)
        kept++
        continue
      }
      const entry = buildObject(obj, (p) => this.mats.get(this.renderMode, { color: p.color, finish: p.finish ?? 'basic' }), this.renderMode === 'xray' ? sh.edgeXray : isCad(this.renderMode) ? sh.edgeCad : sh.edgeDark, this.asyncBuild(obj), this.sharedParts)
      this.builtFrom.set(obj.id, obj.parts.map((p): BuiltArrays => [p.positions, p.indices, p.normals]))
      this.objects.set(obj.id, entry)
      this.stage.objectsRoot.add(entry.group)
      built++
      // an object rebuilt under the same id (new geometry for it) takes its own place: that's a replacement
      if (before.has(obj.id)) replaced = true
      else added.push(obj.id)
    }
    for (const [id, o] of before) {
      const from = this.builtFrom.get(id)
      if (this.objects.has(id) || !from) {
        disposeObject(o)
        continue
      }
      // An object that leaves the plate is kept built for a while: switching to another plate and back, as opening a
      // project of several plates does, then costs no rebuild.
      this.builtFrom.delete(id)
      this.park(id, o, from)
    }
    this.objectBuilds += built
    this.selection = this.hostSelection.rebuilt(this.selection, (id) => this.objects.has(id))
    // The cut follows its model into the new plate by id, or ends when the model is gone.
    if (this.cut) {
      const e = this.objects.get(this.cut.entry.id)
      this.cut = e ? { ...this.cut, entry: e } : null
    }
    this.applyMaterials()
    // A model added beside the others fades in. Not the first plate, a swap of the whole plate (it crossfades), or an
    // object taking another's place (the engine's import replacing the quick draw is meant to be invisible).
    const removed = replaced || [...before.keys()].some((id) => !this.objects.has(id))
    if (added.length && hadAny && !removed && !this.swapping) this.fadeIn(added)
    this.applyExplode()
    this.objectsMoved()
    this.applyToolpathLook()
    // A fresh plate (the first one, a project opened, a plate swap) opens on the whole build plate, not on its parts.
    // a new model swapping in for the old one eases the camera to it from the swap frame (at once under reduced motion)
    if (!opts.keepCamera) this.view('plate', this.swapping ? { animate: true, durationMs: SWAP_REFRAME_MS } : {})
    this.plateSet = { at: t0, buildMs: performance.now() - t0, built, kept }
  }

  /**
   * How setPlate builds this object's big parts: with the mesh workers when there are some, the stand-in first and the
   * final geometry when it comes (platerefined once every part has it).
   */
  private asyncBuild(obj: ViewportObject): AsyncPartBuild | undefined {
    const pool = this.meshPool
    if (!pool) return undefined
    // a copy of a part that already has its final geometry shares it and waits for nothing
    const big = obj.parts.filter((p) => p.indices.length / 3 >= ASYNC_BUILD_TRIANGLES && !sharedFinal(this.sharedParts, p.positions, p.indices, p.normals)).length
    if (big === 0) return undefined
    if (this.refining === 0) this.refineStart = performance.now()
    this.refining += big
    return {
      pool,
      minTriangles: ASYNC_BUILD_TRIANGLES,
      done: (entry) => {
        this.refining--
        if (this.disposed) return
        // its box may have moved by a hair (the creased vertices are the same points); shadows and the frame follow
        if (!entry.disposed) {
          this.shadowDirty = true
          this.invalidate()
        }
        if (this.refining === 0) {
          this.emit('platerefined', { ms: performance.now() - this.refineStart })
          // the warm-up waited for this
          if (this.warm === 'due') this.warmSoon()
        }
      },
    }
  }

  /** Objects fading in, with the stand-in materials they wear until they are whole. */
  private fade: { t0: number | null; parts: { p: PartEntry; mesh: Material; edges: Material; edgeOpacity: number; wide?: Material; wideOpacity: number }[] } | null = null

  private fadeIn(ids: readonly string[]): void {
    if (reducedMotion()) return
    if (this.fade) {
      // a fade still running finishes at once: its parts take their shared materials back
      this.endFade()
      this.applyMaterials()
    }
    const parts: NonNullable<ViewportImpl['fade']>['parts'] = []
    for (const id of ids) {
      for (const p of this.objects.get(id)?.parts ?? []) {
        const mesh = (p.mesh.material as Material).clone()
        mesh.transparent = true
        mesh.opacity = 0
        const edges = (p.edges.material as Material).clone()
        const edgeOpacity = edges.opacity
        edges.opacity = 0
        p.mesh.material = mesh
        p.edges.material = edges
        // the CAD look's wide edges fade with their part
        const wide = p.wide?.visible ? (p.wide.material as Material).clone() : undefined
        const wideOpacity = wide?.opacity ?? 1
        if (wide && p.wide) {
          wide.opacity = 0
          p.wide.material = wide as typeof p.wide.material
        }
        parts.push({ p, mesh, edges, edgeOpacity, ...(wide ? { wide } : {}), wideOpacity })
      }
    }
    // the clock starts on the first frame that draws it, so a slow first frame doesn't eat the fade
    if (parts.length) this.fade = { t0: null, parts }
    this.invalidate()
  }

  /** Advances the fade-in; true while it runs. */
  private stepFade(now: number): boolean {
    const f = this.fade
    if (!f) return false
    f.t0 ??= now
    const k = Math.min(1, (now - f.t0) / FADE_IN_MS)
    const e = 1 - (1 - k) * (1 - k)
    for (const x of f.parts) {
      x.mesh.opacity = e
      x.edges.opacity = x.edgeOpacity * e
      if (x.wide) x.wide.opacity = x.wideOpacity * e
    }
    if (k < 1) return true
    this.endFade()
    this.applyMaterials()
    return false
  }

  /** Drops the stand-in materials (applyMaterials puts the shared ones back). */
  private endFade(): void {
    const f = this.fade
    if (!f) return
    this.fade = null
    for (const x of f.parts) {
      x.mesh.dispose()
      x.edges.dispose()
      x.wide?.dispose()
    }
  }

  private park(id: string, entry: ObjectEntry, from: BuiltArrays[]): void {
    const was = this.parked.get(id)
    if (was) {
      clearTimeout(was.timer)
      disposeObject(was.entry)
    }
    entry.group.removeFromParent()
    const timer = setTimeout(() => {
      if (this.parked.get(id)?.entry !== entry) return
      this.parked.delete(id)
      disposeObject(entry)
    }, PARK_MS)
    this.parked.set(id, { entry, from, timer })
  }

  setTransforms(transforms: Record<string, number[]>): void {
    for (const [id, m] of Object.entries(transforms)) {
      const o = this.objects.get(id)
      if (!o) continue
      o.group.matrix.fromArray(m)
      o.group.matrixWorldNeedsUpdate = true
    }
    // a spread along a bed axis follows the object's new turn
    if (this.explode) this.applyExplode()
    this.objectsMoved()
  }

  setExplode(spec: ExplodeSpec | null): void {
    const was = this.explode
    const wanted = spec && spec.spread > 0 && spec.ids.length ? { ids: [...spec.ids], spread: spec.spread, axis: spec.axis, ...(spec.parts ? { parts: { ...spec.parts } } : {}) } : null
    // An edit tool is on: the parts stay where they print, and the host hears the spread is 0 again.
    if (wanted && this.explodeHolds.size) {
      this.explode = null
      if (was) {
        this.applyExplode()
        this.objectsMoved()
      }
      this.emit('explodeoff', { reason: 'tool' })
      return
    }
    this.explode = wanted
    if (!was && !this.explode) return
    this.applyExplode()
    this.objectsMoved()
  }

  /** Whether an edit tool holds the parts where they print (the exploded view waits until it ends). */
  explodeHeld(): boolean {
    return this.explodeHolds.size > 0
  }

  /**
   * Spread is for looking: an edit tool (`reason` while `on`) puts the parts back where they print before it acts, and
   * the view draws no spread until every tool that holds it has ended.
   */
  private holdExplode(reason: string, on: boolean): void {
    const was = this.explodeHolds.size > 0
    if (on) this.explodeHolds.add(reason)
    else this.explodeHolds.delete(reason)
    const now = this.explodeHolds.size > 0
    if (now) this.dropExplode('tool')
    if (now !== was) this.emit('explodehold', { held: now })
  }

  /** A drag of a model, its arrows, rings or handles starts from where the parts print: the spread goes to 0 first. */
  private dropExplode(reason: 'tool' | 'drag'): void {
    if (!this.explode) return
    this.explode = null
    this.applyExplode()
    this.objectsMoved()
    this.emit('explodeoff', { reason })
  }

  exploded(): Record<string, [number, number, number][]> {
    return Object.fromEntries([...this.explodedAt])
  }

  /** Draws the part meshes where the exploded view puts them, and every other object's parts at home. */
  private applyExplode(): void {
    const spec = this.explode
    const on = new Set(spec?.ids ?? [])
    const next = new Map<string, [number, number, number][]>()
    for (const [id, o] of this.objects) {
      // volumes (modifiers, blockers, negative parts) come after the parts and stay with the object
      const count = Math.min(o.parts.length, spec?.parts?.[id] ?? o.parts.length)
      if (spec && on.has(id) && count > 1) next.set(id, applyExplode(o, spec.spread, spec.axis, count))
      else if (this.explodedAt.has(id) || o.parts.some((p) => p.mesh.position.lengthSq() > 0)) applyExplode(o, 0, 'radial')
    }
    // a parked object that comes back is in `objects` again by now, so the loop above draws it whole
    this.explodedAt = next
  }

  setPartStyle(objectId: string, partIndex: number, style: PartStyle): void {
    const p = this.objects.get(objectId)?.parts[partIndex]
    if (!p) return
    if (style.color) p.color = style.color
    if (style.finish) p.finish = style.finish
    const cutting = this.cutPreview.entry?.id === objectId
    if (cutting) this.cutPreview.detach()
    p.mesh.material = this.mats.get(this.renderMode, { color: this.partColor(p), finish: p.finish })
    if (edgeLook(this.renderMode, this.display).edge === 'cad') {
      const cadEdges = cadEdgesFor(this.renderMode, this.partColor(p))
      p.edges.material = cadEdges.thin
      if (p.wide) p.wide.material = cadEdges.wide
    }
    if (cutting) this.syncCutPreview()
    this.invalidate()
  }

  private objectsMoved(): void {
    this.stage.scene.updateMatrixWorld(true)
    this.stage.requestContact()
    this.shadowDirty = true
    this.invalidate()
  }

  setSelection(ids: string[]): void {
    // ids without an object yet (a plate held while a project opens) show once it is built
    this.selection = this.hostSelection.set(ids, (id) => this.objects.has(id))
    this.invalidate()
  }

  setBrimEars(ears: Record<string, { x: number; y: number; z: number; r: number; error?: boolean; selected?: boolean }[]>): void {
    this.brim.setEars(ears)
    this.invalidate()
  }

  setGapLines(lines: readonly GapLine[]): void {
    this.gaps.set(lines)
    // placed where their objects are now, not at the next frame: lines can arrive with the view still, when someone
    // asks for them, and a read before that frame found them unplaced
    this.gaps.follow((id) => this.objects.get(id)?.group.matrix)
    this.gaps.group.updateMatrixWorld(true)
    this.invalidate()
  }

  setPickRings(rings: readonly PickRing[] | null): void {
    this.pickRings.set(rings)
    this.invalidate()
  }

  setClearance(spec: ClearanceSpec | null): void {
    this.clearance.set(spec)
    this.invalidate()
  }

  setGuides(guides: Guides): void {
    if (this.guides.set(guides)) this.invalidate()
  }

  setProbeHover(on: boolean): void {
    if (this.probeHover && !on) this.emit('probehover', null)
    this.probeHover = on
  }

  setEdgePreview(preview: EdgePreviewSpec | null): void {
    this.holdExplode('edge', preview !== null)
    this.edgeView.set(preview)
    this.invalidate()
  }

  operationPreview(): OperationPreviewShown {
    const push = this.pushView.shows()
    const edge = this.edgeView.shows()
    return { added: push.added || edge.added, removed: push.removed || edge.removed, look: this.opLook.colors() }
  }

  setProbeFaces(on: boolean): void {
    this.holdExplode('probefaces', on)
    this.probeFaces = on
    if (!on && this.tool === 'probe') this.hoverFace(null)
  }

  /** Model's face filter: the face under the pointer lights up as it does for lay on face, outside a tool too. */
  setPickFaces(on: boolean): void {
    const was = this.pickFaces
    this.pickFaces = on
    if (!on && this.tool !== 'face' && this.tool !== 'probe') this.hoverFace(null)
    // Turned on again while the pointer rests (a late edge answer said the edge no longer wins): light the face under
    // it now rather than on the next move.
    if (on && !was && this.tool !== 'probe') this.rehoverFace?.()
  }

  /** Model's Select Other: a left press or a touch held still emits `holdpick`; a touch then opens no menu. */
  setHoldPick(on: boolean): void {
    this.holdPick = on
  }

  /** Everything under a client point, front to back, one entry per flat patch (a ray can cross a patch only once). */
  pickAll(clientX: number, clientY: number): PickAllHit[] {
    return this.mode === 'prepare' ? this.patchesOf(this.pickAllFn({ clientX, clientY })) : []
  }

  /** Ray hits as face patches, one entry per patch, in the order hit. */
  private patchesOf(hits: readonly PickHit[]): PickAllHit[] {
    const out: PickAllHit[] = []
    const seen = new Set<string>()
    for (const h of hits) {
      if (h.face < 0) continue
      const f = this.faceFromHit(h)
      const patch = f ? Math.min(...f.triangles) : h.face
      const key = `${h.entry.id}:${h.part}:${patch}`
      if (seen.has(key)) continue
      seen.add(key)
      const n = f?.pick.normal ?? [0, 0, 1]
      out.push({ objectId: h.entry.id, partIndex: h.part, triangle: h.face, patch, point: this.worldToBed(h.point), depth: h.depth ?? 0, normal: [n[0], n[1], n[2]] })
    }
    return out
  }

  /** A move started by a press that then held still for Select Other: the model goes back and the press is no drag. */
  private dropStillDrag(): void {
    const d = this.drag
    if (!d) return
    this.drag = null
    this.controls.enabled = true
    if (d.group) this.endGroup(d.group, true)
    else {
      d.entry.group.matrix.fromArray(d.start)
      d.entry.group.matrixWorldNeedsUpdate = true
    }
    this.invalidate()
  }

  /** A bed point (mm) on screen, in client pixels. */
  screenOf(p: [number, number, number]): [number, number] {
    return this.toScreen(p)
  }

  /** Model's edge filter: report the triangle under the pointer (`edgehover`) so the app can show the edge it would pick. */
  setPickEdges(on: boolean): void {
    this.pickEdges = on
    if (!on && this.edgeHoverAt) {
      this.edgeHoverAt = ''
      this.emit('edgehover', null)
    }
  }

  /** Model's picked edges as solid bars, and the hovered one fainter, in the pick color. */
  setPickedEdges(picked: readonly MarkLine[], hover: readonly MarkLine[] = []): void {
    // a picked edge is drawn and measured where its part prints, as a picked face is
    this.holdExplode('edges', picked.length > 0)
    if (this.edgeMarks.set(picked, hover, (p) => this.mmPerPx(p))) this.invalidate()
  }

  /** The faces picked in Model, each the patch around a triangle: a light fill and its outline in the pick color, so the
   *  face keeps its shading and anything on it stays readable. */
  setSelectedFaces(faces: readonly { objectId: string; partIndex: number; triangle: number }[]): void {
    // a picked face is drawn and measured on its part where it prints
    this.holdExplode('faces', faces.length > 0)
    for (const o of this.pickedFaces) {
      o.removeFromParent()
      o.geometry.dispose()
      ;(o.material as MeshBasicMaterial).dispose()
    }
    this.pickedFaces = []
    const outline: MarkLine[] = []
    this.stage.objectsRoot.updateMatrixWorld()
    const toRoot = this.stage.objectsRoot.matrixWorld.clone().invert()
    for (const f of faces) {
      const entry = this.objects.get(f.objectId)
      const mesh = entry?.parts[f.partIndex]?.mesh
      const src = mesh?.userData.source as { positions: Float32Array; indices: Uint32Array | Uint16Array } | undefined
      if (!mesh || !src) continue
      const patch = facePatch(src.positions, src.indices, f.triangle)
      if (!patch) continue
      const o = this.faceMesh(src, patch.triangles, 0.14, this.pickColor)
      mesh.add(o)
      this.pickedFaces.push(o)
      // the outline in the objects root's frame, where the edge marks draw
      const m = toRoot.clone().multiply(mesh.matrixWorld)
      const v = new Vector3()
      const put = (p: [number, number, number]): [number, number, number] => (v.set(...p).applyMatrix4(m), [v.x, v.y, v.z])
      for (const l of patchOutline(src.positions, src.indices, patch.triangles)) outline.push({ from: put(l.from), to: put(l.to) })
    }
    this.edgeMarks.setOutline(outline, (p) => this.mmPerPx(p))
    this.invalidate()
  }

  /** A face patch as an overlay mesh in the face color, over the part it lies on. */
  private faceMesh(src: { positions: Float32Array; indices: Uint32Array | Uint16Array }, triangles: readonly number[], opacity: number, color: string): Mesh {
    const pos = new Float32Array(triangles.length * 9)
    triangles.forEach((t, k) => {
      for (let v = 0; v < 3; v++) {
        const vi = 3 * (src.indices[3 * t + v] ?? 0)
        for (let a = 0; a < 3; a++) pos[9 * k + 3 * v + a] = src.positions[vi + a] ?? 0
      }
    })
    const g = new BufferGeometry()
    g.setAttribute('position', new BufferAttribute(pos, 3))
    const m = new MeshBasicMaterial({ color: new Color(color), transparent: true, opacity, depthWrite: false, polygonOffset: true, polygonOffsetFactor: -2, polygonOffsetUnits: -8, toneMapped: false })
    const o = new Mesh(g, m)
    o.raycast = () => {}
    o.renderOrder = 3
    return o
  }

  setBrimHoverRadius(r: number | null): void {
    this.brim.setHoverRadius(r)
    this.invalidate()
  }

  private showBrimRect(x0: number, y0: number, x1: number, y1: number, mode: 'add' | 'remove'): void {
    if (typeof document === 'undefined') return
    let r = this.brimRectEl
    if (!r) {
      r = document.createElement('div')
      r.style.cssText = 'position:fixed;pointer-events:none;z-index:20;border-radius:2px;border:1px dashed'
      document.body.appendChild(r)
      this.brimRectEl = r
    }
    const c = mode === 'remove' ? this.theme.scene.overhangRed : this.theme.scene.selection
    r.style.borderColor = c
    r.style.background = `${c}22`
    r.style.left = `${Math.min(x0, x1)}px`
    r.style.top = `${Math.min(y0, y1)}px`
    r.style.width = `${Math.abs(x1 - x0)}px`
    r.style.height = `${Math.abs(y1 - y0)}px`
    r.style.display = 'block'
  }

  /** Model: a Shift and left drag that starts on empty space draws a box that selects objects (setBoxSelect). */
  setBoxSelect(on: boolean): void {
    this.boxSelect = on
  }

  /** Left to right selects what is fully inside, solid; right to left anything it touches, dashed. */
  private showBoxRect(x0: number, y0: number, x1: number, y1: number): void {
    if (typeof document === 'undefined') return
    let r = this.boxRectEl
    if (!r) {
      r = document.createElement('div')
      r.dataset['testid'] = 'model-box-select'
      r.style.cssText = 'position:fixed;pointer-events:none;z-index:20;border-radius:2px;border:1px solid'
      document.body.appendChild(r)
      this.boxRectEl = r
    }
    const dir = boxDir(x0, x1)
    const c = this.theme.scene.selection
    r.dataset['dir'] = dir
    r.style.borderStyle = dir === 'inside' ? 'solid' : 'dashed'
    r.style.borderColor = c
    r.style.background = `${c}1a`
    r.style.left = `${Math.min(x0, x1)}px`
    r.style.top = `${Math.min(y0, y1)}px`
    r.style.width = `${Math.abs(x1 - x0)}px`
    r.style.height = `${Math.abs(y1 - y0)}px`
    r.style.display = 'block'
  }

  /** The objects a box picks, by their screen bounds: inside, or touching for a right to left box. */
  private boxObjects(x0: number, y0: number, x1: number, y1: number): string[] {
    const rc = this.canvas.getBoundingClientRect()
    const box = { l: Math.min(x0, x1), r: Math.max(x0, x1), t: Math.min(y0, y1), b: Math.max(y0, y1) }
    const dir = boxDir(x0, x1)
    const m = this.stage.bedMatrix()
    const v = new Vector3()
    const out: string[] = []
    for (const o of this.objects.values()) {
      const b = this.bedBox(o)
      if (b.isEmpty()) continue
      let l = Infinity, r = -Infinity, t = Infinity, bt = -Infinity
      for (let i = 0; i < 8; i++) {
        v.set(i & 1 ? b.max.x : b.min.x, i & 2 ? b.max.y : b.min.y, i & 4 ? b.max.z : b.min.z).applyMatrix4(m).project(this.camera)
        const sx = rc.left + (v.x * 0.5 + 0.5) * rc.width
        const sy = rc.top + (-v.y * 0.5 + 0.5) * rc.height
        l = Math.min(l, sx); r = Math.max(r, sx); t = Math.min(t, sy); bt = Math.max(bt, sy)
      }
      if (boxPicks(box, { l, r, t, b: bt }, dir)) out.push(o.id)
    }
    return out
  }

  private hideBrimRect(): void {
    if (this.brimRectEl) this.brimRectEl.style.display = 'none'
  }

  /** Emits the ears whose centers lie inside a screen rectangle, one event per object. */
  private brimRectSelect(x0: number, y0: number, x1: number, y1: number, mode: 'add' | 'remove'): void {
    const rc = this.canvas.getBoundingClientRect()
    const [l, r] = [Math.min(x0, x1), Math.max(x0, x1)]
    const [t, b] = [Math.min(y0, y1), Math.max(y0, y1)]
    this.stage.scene.updateMatrixWorld(true)
    const m = this.stage.bedRoot.matrixWorld
    const v = new Vector3()
    const hits = new Map<string, number[]>()
    // As in Orca (get_unobscured_idxs), an ear behind the model is skipped. The ear and a point just above it are tested,
    // so an ear is not hidden by every small irregularity on the model.
    const meshes: Mesh[] = []
    for (const o of this.objects.values()) for (const p of o.parts) meshes.push(p.mesh)
    const rc3 = new Raycaster()
    const cam = this.camera.getWorldPosition(new Vector3())
    const visible = (pt: Vector3): boolean => {
      const dir = pt.clone().sub(cam)
      const dist = dir.length()
      rc3.set(cam, dir.normalize())
      rc3.far = dist
      const h = rc3.intersectObjects(meshes, false)[0]
      return !h || h.distance > dist - 0.4
    }
    this.brim.forEachEar((id, i, e) => {
      v.set(e.x, e.y, e.z).applyMatrix4(m).project(this.camera)
      if (v.z > 1) return
      const sx = rc.left + (v.x * 0.5 + 0.5) * rc.width
      const sy = rc.top + (-v.y * 0.5 + 0.5) * rc.height
      if (sx < l || sx > r || sy < t || sy > b) return
      const at = new Vector3(e.x, e.y, e.z + 0.1).applyMatrix4(m)
      const above = new Vector3(e.x, e.y, e.z + 1.5).applyMatrix4(m)
      if (visible(at) || visible(above)) hits.set(id, [...(hits.get(id) ?? []), i])
    })
    for (const [objectId, indices] of hits) this.emit('brimselect', { objectId, indices, mode })
  }

  /** Lets presses on a model move it (the default), only on a model already selected ('selected'), or only select it. */
  setMovable(on: ModelMoves): void {
    this.movable = on
    if (!on) this.drag = null
  }

  setTool(tool: PlateTool): void {
    this.tool = tool
    // lay on face, paint, brim ears and the probe (measure and the Model tools) act on the parts where they print
    this.holdExplode('tool', tool === 'face' || tool === 'paint' || tool === 'brim' || tool === 'probe')
    if (tool !== 'brim' && this.brim.setHover(null)) this.invalidate()
    if (tool !== 'face' && tool !== 'probe') this.hoverFace(null)
    this.painter.setActive(tool === 'paint')
    this.applyToolpathLook()
    this.invalidate()
  }

  /** Union of the model's part boxes in its own frame. */
  private localBox(entry: ObjectEntry): Box3 {
    const b = new Box3()
    // Part geometry never changes after it is built (transforms live on the group), so its box is computed once.
    for (const p of entry.parts) {
      const g = p.mesh.geometry
      if (!g.boundingBox) g.computeBoundingBox()
      if (g.boundingBox) b.union(g.boundingBox)
    }
    return b
  }

  /** What the scale handles act on: one object in its own frame, or a multi-selection in the bed's frame. */
  private scaleTarget(): { entry: ObjectEntry; obj: Object3D; box: Box3; group: ObjectEntry[] | null } | null {
    if (this.tool !== 'scale' || this.mode !== 'prepare') return null
    const sel = this.selectedEntries()
    const first = sel[0]
    if (!first) return null
    if (sel.length === 1) return { entry: first, obj: first.group, box: this.localBox(first), group: null }
    return { entry: first, obj: this.multiFrame, box: this.groupBedBox(sel), group: sel }
  }

  scaleHandles(): Partial<Record<HandleId, [number, number]>> | null {
    const t = this.scaleTarget()
    if (!t) return null
    this.updateGizmo()
    const world = this.gizmo.handleWorld(t.obj, t.box)
    const r = this.canvas.getBoundingClientRect()
    const out: Partial<Record<HandleId, [number, number]>> = {}
    for (const k of Object.keys(world) as HandleId[]) {
      const p = world[k]
      if (!p) continue
      const v = new Vector3(...p).project(this.camera)
      out[k] = [((v.x + 1) / 2) * r.width, ((1 - v.y) / 2) * r.height]
    }
    return out
  }

  /** True when the key of a binding is down (null never is). */
  private modDown(key: ModKey | null, state = this.keys): boolean {
    return key !== null && state[key]
  }

  private updateGizmo(): void {
    const t = this.scaleTarget()
    const b = this.controlsMap.gizmo.scale
    const pinned = this.scaleDrag ? this.pinned(this.scaleDrag.pinAtStart) : this.modDown(b.pinKey)
    this.gizmo.update(t?.obj ?? null, t?.box ?? null, this.camera, this.height, this.camera.fov, { layout: b.layout, pivot: b.pivot, pinned, uniformOnly: !!t?.group })
  }

  /** Whether the pin key counts as held: read at the start of the drag (Orca) or live (Bambu Studio). */
  private pinned(atStart: boolean): boolean {
    const b = this.controlsMap.gizmo.scale
    return b.pinKey === null ? false : b.pinMode === 'at-start' ? atStart : this.modDown(b.pinKey)
  }

  private scaleDown(ray: Raycaster): boolean {
    const t = this.scaleTarget()
    if (!t) return false
    this.updateGizmo()
    const kind = this.gizmo.hit(ray)
    if (!kind) return false
    this.dropExplode('drag')
    t.obj.updateMatrixWorld(true)
    const b = this.controlsMap.gizmo.scale
    this.scaleDrag = {
      entry: t.entry,
      obj: t.obj,
      group: t.group ? this.startsOf(t.group) : null,
      kind,
      start: t.obj.matrix.toArray(),
      box: t.box.clone(),
      startRay: { o: ray.ray.origin.toArray() as V3, d: ray.ray.direction.toArray() as V3 },
      pinAtStart: this.modDown(b.pinKey),
      startRatioT: null,
    }
    this.gizmo.setDragging(kind)
    this.controls.enabled = false
    return true
  }

  /**
   * Factors of the running drag for a ray, or null when the ray cannot be turned into a ratio. The source of the ratio, the
   * pivot, the pin and snap keys and the layout all come from the preset's scale bindings (gizmobindings.ts).
   */
  private scaleFactors(ray: { o: V3; d: V3 }): { factors: V3; anchor: V3 } | null {
    const d = this.scaleDrag
    if (!d) return null
    const b = this.controlsMap.gizmo.scale
    const { kind, box } = d
    const min = box.min.toArray() as V3
    const max = box.max.toArray() as V3
    const origin = { layout: b.layout, pivot: b.pivot, cornerPinLocksZ: b.cornerPinLocksZ }
    const pinned = this.pinned(d.pinAtStart)
    const m = new Matrix4().fromArray(d.start)
    const parent = d.obj.parent
    parent?.updateMatrixWorld(true)
    const toWorld = new Matrix4().multiplyMatrices(parent?.matrixWorld ?? new Matrix4(), m)
    const world = (p: V3): V3 => new Vector3(...p).applyMatrix4(toWorld).toArray() as V3
    const pivotWorld = world(ratioPivotFor(kind, min, max, origin, pinned))
    const handleWorld = world(handleLocal(kind, min, max, b.layout))
    const len = Math.hypot(handleWorld[0] - pivotWorld[0], handleWorld[1] - pivotWorld[1], handleWorld[2] - pivotWorld[2])
    if (len < 1e-6) return null
    let f: number
    if (b.ratio === 'line') {
      const dir: V3 = [(handleWorld[0] - pivotWorld[0]) / len, (handleWorld[1] - pivotWorld[1]) / len, (handleWorld[2] - pivotWorld[2]) / len]
      const tNow = nearestOnLine(ray.o, ray.d, pivotWorld, dir)
      const tStart = nearestOnLine(d.startRay.o, d.startRay.d, pivotWorld, dir)
      if (tNow === null || tStart === null) return null
      f = ratioLine(tNow, tStart, len)
    } else if (b.ratio === 'point') {
      f = ratioPoint(ray.o, ray.d, handleWorld, pivotWorld)
    } else {
      const upWorld = new Vector3(0, 0, 1).transformDirection(toWorld).toArray() as V3
      f = ratioPlane(ray.o, ray.d, handleWorld, pivotWorld, upWorld, handleAxis(kind) === 'z')
    }
    if (f <= 0) return null
    if (this.modDown(b.snapKey)) f = snapScale(f, b.snapStep)
    const scaleMm = toWorld.getMaxScaleOnAxis()
    const sizes = [(max[0] - min[0]) * scaleMm, (max[1] - min[1]) * scaleMm, (max[2] - min[2]) * scaleMm] as V3
    f = Math.max(clampScale(f), minFactorFor(kind, sizes, b.minSizeMm))
    const lockZ = pinned && b.cornerPinLocksZ && handleAxis(kind) === 'uniform'
    return { factors: factorsFor(kind, f, lockZ), anchor: pivotFor(kind, min, max, origin, pinned) }
  }

  private scaleMove(ray: Raycaster, e: PointerEvent): void {
    const d = this.scaleDrag
    if (!d) return
    this.keys = { shift: e.shiftKey, ctrl: e.ctrlKey || e.metaKey, alt: e.altKey }
    const r = this.scaleFactors({ o: ray.ray.origin.toArray() as V3, d: ray.ray.direction.toArray() as V3 })
    if (!r) return
    const m = scaleTransform(d.start, r.factors, r.anchor)
    this.emit('scale', { id: d.entry.id, factors: r.factors, uniform: handleAxis(d.kind) === 'uniform', snapped: this.modDown(this.controlsMap.gizmo.scale.snapKey) })
    // a multi-selection: the frame starts as the bed's, so m is the scale about the group's anchor in bed coordinates
    if (d.group) this.placeGroup(applyToAll(d.group, m), false)
    else {
      d.entry.group.matrix.fromArray(m)
      d.entry.group.matrixWorldNeedsUpdate = true
      this.emit('transform', { id: d.entry.id, transform: m, final: false })
    }
    this.invalidate()
  }

  private scaleEnd(cancel: boolean): void {
    const d = this.scaleDrag
    if (!d) return
    this.scaleDrag = null
    this.gizmo.setDragging(null)
    this.controls.enabled = true
    if (d.group) this.endGroup(d.group, cancel)
    else if (cancel) {
      d.entry.group.matrix.fromArray(d.start)
      d.entry.group.matrixWorldNeedsUpdate = true
    } else this.emit('transform', { id: d.entry.id, transform: d.entry.group.matrix.toArray(), final: true })
    this.objectsMoved()
    this.invalidate()
  }

  // ---------- multi-selection ----------

  /** The selected objects, in selection order. */
  private selectedEntries(): ObjectEntry[] {
    return this.selection.map((id) => this.objects.get(id)).filter((o): o is ObjectEntry => !!o)
  }

  /** The box round several objects, in bed coordinates. */
  private groupBedBox(entries: readonly ObjectEntry[]): Box3 {
    const b = new Box3()
    for (const o of entries) b.union(this.bedBox(o))
    return b
  }

  private startsOf(entries: readonly ObjectEntry[]): Map<string, number[]> {
    return new Map(entries.map((o) => [o.id, o.group.matrix.toArray()]))
  }

  /** Puts each object of a group where `transforms` says and reports it. */
  private placeGroup(transforms: ReadonlyMap<string, number[]>, final: boolean): void {
    for (const [id, m] of transforms) {
      const o = this.objects.get(id)
      if (!o) continue
      o.group.matrix.fromArray(m)
      o.group.matrixWorldNeedsUpdate = true
      this.emit('transform', { id, transform: m, final })
    }
  }

  /** Ends a group's drag: back to the starts, or the final transform of each. */
  private endGroup(starts: ReadonlyMap<string, number[]>, cancel: boolean): void {
    if (cancel) {
      for (const [id, m] of starts) {
        const o = this.objects.get(id)
        if (!o) continue
        o.group.matrix.fromArray(m)
        o.group.matrixWorldNeedsUpdate = true
      }
      return
    }
    for (const id of starts.keys()) {
      const o = this.objects.get(id)
      if (o) this.emit('transform', { id, transform: o.group.matrix.toArray(), final: true })
    }
  }

  /** The lowest point of several objects over the bed, from their vertices. */
  private groupMinZ(entries: readonly ObjectEntry[]): number {
    let z = Infinity
    const toBed = this.stage.bedMatrix().invert()
    for (const o of entries) z = Math.min(z, this.homeBox(o, true).applyMatrix4(toBed).min.z)
    return z
  }

  /**
   * The object's box in the scene with its parts where they print, whatever the exploded view draws: every edit and
   * every number reported reads this, never the parts' spread positions. `precise` measures the vertices.
   */
  private homeBox(o: ObjectEntry, precise = false): Box3 {
    const moved = o.parts.filter((p) => p.mesh.position.lengthSq() > 0).map((p) => [p, p.mesh.position.clone()] as const)
    for (const [p] of moved) p.mesh.position.set(0, 0, 0)
    o.group.updateMatrixWorld(true)
    const b = new Box3().setFromObject(o.group, precise)
    for (const [p, at] of moved) p.mesh.position.copy(at)
    if (moved.length) o.group.updateMatrixWorld(true)
    return b
  }

  // ---------- move arrows ----------

  setMoveHandles(on: boolean): void {
    this.moveHandles = on
    this.invalidate()
  }

  private moveTarget(): ObjectEntry[] | null {
    if (!this.moveHandles || this.tool !== 'move' || this.mode !== 'prepare' || this.cut) return null
    const sel = this.selectedEntries()
    return sel.length ? sel : null
  }

  /** Where the arrows start (the middle of the model's box, or of a multi-selection's, bed mm) and how long they are, mm. */
  private arrowLayout(entries: readonly ObjectEntry[]): { origin: [number, number, number]; length: number } {
    const one = entries.length === 1 ? entries[0] : undefined
    const b = one ? this.localBox(one) : this.groupBedBox(entries)
    if (b.isEmpty()) b.set(new Vector3(), new Vector3())
    const c = b.getCenter(new Vector3())
    const origin = (one ? c.applyMatrix4(one.group.matrix) : c).toArray() as [number, number, number]
    return { origin, length: ARROW_PX * this.mmPerPx(origin) }
  }

  private updateArrows(): void {
    const t = this.moveTarget()
    if (!t) {
      if (this.moveArrows.visible) this.moveArrows.show(false)
      return
    }
    const l = this.arrowLayout(t)
    this.moveArrows.place(l.origin, l.length)
    this.moveArrows.show(true)
  }

  private arrowUnder(ray: Raycaster, px = HANDLE_REACH_PX): ArrowAxis | null {
    const t = this.moveTarget()
    if (!t) return null
    const { o, d } = this.bedRay(ray)
    const l = this.arrowLayout(t)
    const reach = px * this.mmPerPx(l.origin)
    let best: ArrowAxis | null = null
    let bestD = reach
    for (const id of ['x', 'y', 'z'] as const) {
      const dist = rayToSegment(o, d, l.origin, arrowDir(id), l.length)
      if (dist < bestD) {
        bestD = dist
        best = id
      }
    }
    return best
  }

  private arrowHover(ray: Raycaster): void {
    const id = this.arrowUnder(ray)
    if (this.moveArrows.setHover(id)) {
      this.canvas.style.cursor = id ? 'pointer' : ''
      this.invalidate()
    }
  }

  private arrowDown(ray: Raycaster, e: PointerEvent): boolean {
    const t = this.moveTarget()
    const axis = t ? this.arrowUnder(ray, handleReach(e)) : null
    if (!t || !axis) return false
    this.dropExplode('drag')
    this.settleNow?.()
    const { o, d } = this.bedRay(ray)
    const { origin } = this.arrowLayout(t)
    const t0 = alongAxis(o, d, origin, arrowDir(axis))
    if (t0 === null) return false
    // z stops where the lowest point of the model, or of the whole selection, meets the bed
    const minZ = this.groupMinZ(t)
    const first = t[0]!
    const gb = this.groupBedBox(t)
    this.arrowDrag = { entry: first, group: t.length > 1 ? this.startsOf(t) : null, axis, start: first.group.matrix.toArray(), origin, t0, minDelta: axis === 'z' ? -Math.max(0, minZ) : -Infinity, delta: 0, box0: { min: [gb.min.x, gb.min.y], max: [gb.max.x, gb.max.y] }, press: [e.clientX, e.clientY], pointerType: e.pointerType }
    this.moveArrows.setActive(axis)
    this.controls.enabled = false
    this.showGizmoLabel(e.clientX, e.clientY, this.arrowText(0))
    this.invalidate()
    return true
  }

  private arrowText(delta: number): string {
    const a = this.arrowDrag?.axis.toUpperCase() ?? ''
    return `${a} ${delta >= 0 ? '+' : ''}${delta.toFixed(1)} mm`
  }

  private arrowMove(ray: Raycaster, e?: { clientX: number; clientY: number }): void {
    const g = this.arrowDrag
    if (!g) return
    const { o, d } = this.bedRay(ray)
    const dir = arrowDir(g.axis)
    const t = alongAxis(o, d, g.origin, dir)
    if (t === null) return
    g.delta = Math.max(g.minDelta, t - g.t0)
    // A finger on the X or Y arrow can take the part past an edge for the app's edge hook, as far as the hook allows.
    const edge = e ? this.arrowEdge(g, e) : (g.edge ?? null)
    if (edge && this.edgeHook && g.axis !== 'z') {
      const reach = this.edgeHook.reachMm()
      const bed = this.stage.bed
      const i = g.axis === 'x' ? 0 : 1
      const size = i === 0 ? bed.widthMm : bed.depthMm
      g.delta = Math.max(-g.box0.max[i]! - reach, Math.min(size - g.box0.min[i]! + reach, g.delta))
      const dx = i === 0 ? g.delta : 0
      const dy = i === 1 ? g.delta : 0
      edge.box = { min: [g.box0.min[0] + dx, g.box0.min[1] + dy], max: [g.box0.max[0] + dx, g.box0.max[1] + dy] }
      if (e) edge.client = [e.clientX, e.clientY]
    }
    this.setGizmoLabel(this.arrowText(g.delta))
    if (edge && this.edgeHook) this.edgeHook.move(this.edgeInfo(edge))
    if (g.group) {
      this.placeGroup(applyToAll(g.group, new Matrix4().makeTranslation(dir[0] * g.delta, dir[1] * g.delta, dir[2] * g.delta).toArray()), false)
      return this.invalidate()
    }
    const m = g.start.slice()
    m[12] = (m[12] ?? 0) + dir[0] * g.delta
    m[13] = (m[13] ?? 0) + dir[1] * g.delta
    m[14] = (m[14] ?? 0) + dir[2] * g.delta
    g.entry.group.matrix.fromArray(m)
    g.entry.group.matrixWorldNeedsUpdate = true
    this.emit('transform', { id: g.entry.id, transform: m, final: false })
    this.invalidate()
  }

  private arrowEnd(cancel: boolean): void {
    const g = this.arrowDrag
    if (!g) return
    this.arrowDrag = null
    this.moveArrows.setActive(null)
    this.controls.enabled = true
    this.hideGizmoLabel()
    if (g.edge) {
      if (cancel) this.edgeHook?.cancel()
      else if (this.edgeRelease(g.edge)) return this.objectsMoved()
    }
    if (g.group) this.endGroup(g.group, cancel)
    else if (cancel) {
      g.entry.group.matrix.fromArray(g.start)
      g.entry.group.matrixWorldNeedsUpdate = true
    } else this.emit('transform', { id: g.entry.id, transform: g.entry.group.matrix.toArray(), final: true })
    this.objectsMoved()
  }

  // ---------- rotate rings ----------

  private rotateTarget(): ObjectEntry[] | null {
    if (this.tool !== 'rotate' || this.mode !== 'prepare' || this.cut) return null
    const sel = this.selectedEntries()
    return sel.length ? sel : null
  }

  /** Center of the model's box, or of a multi-selection's, and a ring radius a little wider than the box, bed coordinates. */
  private ringLayout(entries: readonly ObjectEntry[]): { center: V3; radius: number } {
    const one = entries.length === 1 ? entries[0] : undefined
    if (!one) {
      const g = this.groupBedBox(entries)
      return { center: g.getCenter(new Vector3()).toArray() as V3, radius: Math.max(4, (g.getSize(new Vector3()).length() / 2) * 1.08) }
    }
    const b = this.localBox(one)
    if (b.isEmpty()) b.set(new Vector3(), new Vector3())
    const m = one.group.matrix
    const c = b.getCenter(new Vector3()).applyMatrix4(m)
    const half = b.getSize(new Vector3()).length() / 2
    return { center: c.toArray() as V3, radius: Math.max(4, half * m.getMaxScaleOnAxis() * 1.08) }
  }

  /** The rings' axes: the bed's or the model's own; a multi-selection turns about the bed's. */
  private ringAxesOf(entries: readonly ObjectEntry[]): ReturnType<typeof ringAxes> {
    const one = entries.length === 1 ? entries[0] : undefined
    return one ? ringAxes(one.group.matrix.elements, this.rotSpace) : ringAxes(new Matrix4().elements, 'world')
  }

  /** A ray in bed coordinates. */
  private bedRay(ray: Raycaster): { o: V3; d: V3 } {
    const inv = this.stage.bedMatrix().invert()
    return { o: ray.ray.origin.clone().applyMatrix4(inv).toArray() as V3, d: ray.ray.direction.clone().transformDirection(inv).toArray() as V3 }
  }

  /** Millimeters per screen pixel at a bed point. */
  private mmPerPx(p: V3): number {
    const w = new Vector3(...p).applyMatrix4(this.stage.bedMatrix())
    const dist = this.camera.position.distanceTo(w)
    return (2 * dist * Math.tan((this.camera.fov * Math.PI) / 360)) / Math.max(1, this.height)
  }

  /** A bed point on screen, in client pixels. */
  private toScreen(p: V3): [number, number] {
    const v = new Vector3(...p).applyMatrix4(this.stage.bedMatrix()).project(this.camera)
    const r = this.canvas.getBoundingClientRect()
    return [r.left + ((v.x + 1) / 2) * r.width, r.top + ((1 - v.y) / 2) * r.height]
  }

  /** Starts a ring drag: where the ring was grabbed, and the screen tangent there for a ring seen edge on. */
  private ringStart(o: V3, d: V3, center: V3, dir: V3, radius: number, e: { clientX: number; clientY: number }): RingDrag {
    const ud = unit(d)
    const hit = rayPlane(o, d, center, dir)
    const edgeOn = !hit || Math.abs(ud[0] * dir[0] + ud[1] * dir[1] + ud[2] * dir[2]) < 0.15
    // Grabbed edge on, the ring counts as grabbed at its point nearest the camera.
    const raw: V3 = hit && !edgeOn ? [hit[0] - center[0], hit[1] - center[1], hit[2] - center[2]] : [-ud[0], -ud[1], -ud[2]]
    const k = raw[0] * dir[0] + raw[1] * dir[1] + raw[2] * dir[2]
    const from = unit([raw[0] - dir[0] * k, raw[1] - dir[1] * k, raw[2] - dir[2] * k])
    const at: V3 = [center[0] + from[0] * radius, center[1] + from[1] * radius, center[2] + from[2] * radius]
    const t = turnVector(from, dir, 0.05)
    const s0 = this.toScreen(at)
    const s1 = this.toScreen([center[0] + t[0] * radius, center[1] + t[1] * radius, center[2] + t[2] * radius])
    const sc = this.toScreen(center)
    const tl = Math.hypot(s1[0] - s0[0], s1[1] - s0[1]) || 1
    return { center, radius, dir, from, angle: 0, edgeOn, x0: e.clientX, y0: e.clientY, tangent: [(s1[0] - s0[0]) / tl, (s1[1] - s0[1]) / tl], rpx: Math.max(20, Math.hypot(s0[0] - sc[0], s0[1] - sc[1])) }
  }

  /** The turn of a ring drag for a pointer position, before snapping. */
  private ringAngle(g: RingDrag, ray: Raycaster, e: { clientX: number; clientY: number }): number {
    if (g.edgeOn) return ((e.clientX - g.x0) * g.tangent[0] + (e.clientY - g.y0) * g.tangent[1]) / g.rpx
    const { o, d } = this.bedRay(ray)
    const p = rayPlane(o, d, g.center, g.dir)
    if (!p) return g.angle
    return unwrapAngle(g.angle, angleAround(g.from, [p[0] - g.center[0], p[1] - g.center[1], p[2] - g.center[2]], g.dir))
  }

  private updateRings(): void {
    const t = this.rotateTarget()
    if (!t) {
      if (this.rotRings.visible) this.rotRings.show(false)
      return
    }
    const l = this.rotDrag ?? this.ringLayout(t)
    const axes = this.ringAxesOf(t)
    for (const id of ['x', 'y', 'z'] as const) this.rotRings.place(id, l.center, axes[id], l.radius)
    this.rotRings.show(true)
  }

  private ringUnder(ray: Raycaster, px = HANDLE_REACH_PX): RingAxis | null {
    const t = this.rotateTarget()
    if (!t) return null
    const { o, d } = this.bedRay(ray)
    const l = this.ringLayout(t)
    const axes = this.ringAxesOf(t)
    return pickRing(o, d, l.center, (['x', 'y', 'z'] as const).map((id) => ({ id, axis: axes[id] })), l.radius, px * this.mmPerPx(l.center))
  }

  private ringHover(ray: Raycaster): void {
    const id = this.ringUnder(ray)
    if (this.rotRings.setHover(id)) {
      this.canvas.style.cursor = id ? 'pointer' : ''
      this.invalidate()
    }
  }

  private rotDown(ray: Raycaster, e: PointerEvent): boolean {
    const t = this.rotateTarget()
    const axis = t ? this.ringUnder(ray, handleReach(e)) : null
    if (!t || !axis) return false
    this.dropExplode('drag')
    const { o, d } = this.bedRay(ray)
    const l = this.ringLayout(t)
    const dir = this.ringAxesOf(t)[axis]
    const first = t[0]!
    this.rotDrag = { ...this.ringStart(o, d, l.center, dir, l.radius, e), entry: first, group: t.length > 1 ? this.startsOf(t) : null, axis, start: first.group.matrix.toArray(), shown: 0, snapped: false }
    this.rotRings.setActive(axis)
    this.controls.enabled = false
    this.showGizmoLabel(e.clientX, e.clientY, this.rotText(0, false))
    this.invalidate()
    return true
  }

  private rotText(rad: number, snapped: boolean): string {
    const d = this.rotDrag
    const deg = (rad * 180) / Math.PI
    const axis = d ? d.axis.toUpperCase() : ''
    return `${this.rotSpace === 'local' ? 'Object ' : ''}${axis} ${snapped ? Math.round(deg) : deg.toFixed(1)}°`
  }

  private rotMove(ray: Raycaster, e: PointerEvent): void {
    const d = this.rotDrag
    if (!d) return
    d.angle = this.ringAngle(d, ray, e)
    const rb = this.controlsMap.gizmo.rotate
    const snapped = this.modDown(rb.snapKey, { shift: e.shiftKey, ctrl: e.ctrlKey || e.metaKey, alt: e.altKey })
    const a = snapped ? snapAngle(d.angle, rb.snapStepDeg) : d.angle
    d.shown = a
    d.snapped = snapped
    this.rotRings.sweep(d.center, d.dir, d.from, a, d.radius)
    this.setGizmoLabel(this.rotText(a, snapped))
    this.emit('rotate', { id: d.entry.id, axis: d.axis, space: d.group ? 'world' : this.rotSpace, angleDeg: (a * 180) / Math.PI, snapped, final: false })
    if (d.group) {
      // the whole selection turns about its middle, each object with it
      this.placeGroup(applyToAll(d.group, rotateAbout(new Matrix4().elements, d.center, d.dir, a)), false)
      return this.invalidate()
    }
    const m = rotateAbout(d.start, d.center, d.dir, a)
    d.entry.group.matrix.fromArray(m)
    d.entry.group.matrixWorldNeedsUpdate = true
    this.emit('transform', { id: d.entry.id, transform: m, final: false })
    this.invalidate()
  }

  private rotEnd(cancel: boolean): void {
    const d = this.rotDrag
    if (!d) return
    this.rotDrag = null
    this.rotRings.setActive(null)
    this.controls.enabled = true
    this.hideGizmoLabel()
    if (d.group) {
      // a turn about a tilted axis sets the selection down on the bed as a whole, the way one model is
      if (!cancel && Math.abs(d.dir[2]) < 0.9999) {
        const entries = [...d.group.keys()].map((id) => this.objects.get(id)).filter((o): o is ObjectEntry => !!o)
        const z = this.groupMinZ(entries)
        if (Number.isFinite(z)) for (const o of entries) {
          o.group.matrix.elements[14] = (o.group.matrix.elements[14] ?? 0) - z
          o.group.matrixWorldNeedsUpdate = true
        }
      }
      if (!cancel) this.emit('rotate', { id: d.entry.id, axis: d.axis, space: 'world', angleDeg: (d.shown * 180) / Math.PI, snapped: d.snapped, final: true })
      this.endGroup(d.group, cancel)
      return this.objectsMoved()
    }
    const g = d.entry.group
    if (cancel) {
      g.matrix.fromArray(d.start)
      g.matrixWorldNeedsUpdate = true
    } else {
      // A turn about a tilted axis puts the model back on the bed, as Orca does after a rotation.
      if (Math.abs(d.dir[2]) < 0.9999) {
        const b = this.homeBox(d.entry, true).applyMatrix4(this.stage.bedMatrix().invert())
        if (!b.isEmpty()) g.matrix.elements[14] = (g.matrix.elements[14] ?? 0) - b.min.z
        g.matrixWorldNeedsUpdate = true
      }
      this.emit('rotate', { id: d.entry.id, axis: d.axis, space: this.rotSpace, angleDeg: (d.shown * 180) / Math.PI, snapped: d.snapped, final: true })
      this.emit('transform', { id: d.entry.id, transform: g.matrix.toArray(), final: true })
    }
    this.objectsMoved()
  }

  setRotateSpace(space: RotateSpace): void {
    if (space === this.rotSpace) return
    this.rotSpace = space
    this.invalidate()
  }

  rotateHandles(): Partial<Record<RingAxis, [number, number]>> | null {
    const t = this.rotateTarget()
    if (!t) return null
    const l = this.ringLayout(t)
    const axes = this.ringAxesOf(t)
    const cam = this.camera.position.clone().applyMatrix4(this.stage.bedMatrix().invert())
    const toCam: V3 = [cam.x - l.center[0], cam.y - l.center[1], cam.z - l.center[2]]
    const r = this.canvas.getBoundingClientRect()
    const out: Partial<Record<RingAxis, [number, number]>> = {}
    for (const id of ['x', 'y', 'z'] as const) {
      // The point of each ring on the camera's side, where it is easiest to grab.
      const n = axes[id]
      const k = toCam[0] * n[0] + toCam[1] * n[1] + toCam[2] * n[2]
      const f = unit([toCam[0] - n[0] * k, toCam[1] - n[1] * k, toCam[2] - n[2] * k])
      const s = this.toScreen([l.center[0] + f[0] * l.radius, l.center[1] + f[1] * l.radius, l.center[2] + f[2] * l.radius])
      out[id] = [s[0] - r.left, s[1] - r.top]
    }
    return out
  }

  /** The value of a running drag next to the cursor. Placed once when the drag starts; a move only changes its text. */
  private showGizmoLabel(x: number, y: number, text: string): void {
    if (typeof document === 'undefined') return
    let el = this.gizmoLabel
    if (!el) {
      el = document.createElement('div')
      el.className = 'vp-gizmo-label'
      el.setAttribute('role', 'status')
      // A small lifted surface: the host's tokens when it has them, a plain dark label when it does not.
      el.style.cssText =
        'position:fixed;pointer-events:none;z-index:20;padding:2px 6px;border-radius:var(--r-sm,4px);' +
        'font:500 12px/1.4 ui-monospace,SFMono-Regular,Menlo,monospace;color:var(--fg,#f8f8f2);' +
        'background:color-mix(in srgb,var(--ink-3,#1e1f29) 90%,transparent);border:1px solid var(--line,transparent);' +
        'box-shadow:var(--shadow-float,none);-webkit-backdrop-filter:var(--lift-glass,none);backdrop-filter:var(--lift-glass,none)'
      document.body.appendChild(el)
      this.gizmoLabel = el
    }
    el.textContent = text
    el.style.left = `${x + 16}px`
    el.style.top = `${y - 30}px`
    el.style.display = 'block'
  }

  private setGizmoLabel(text: string): void {
    if (this.gizmoLabel) this.gizmoLabel.textContent = text
  }

  private hideGizmoLabel(): void {
    if (this.gizmoLabel) this.gizmoLabel.style.display = 'none'
  }

  // ---------- cut plane ----------

  setCutPlane(cut: CutPlaneSpec | null): void {
    this.holdExplode('cut', cut !== null)
    const entry = cut ? this.objects.get(cut.objectId) : undefined
    if (!cut || !entry) {
      if (!this.cut && !this.cutPreview.entry) return
      this.cutEnd(true)
      this.cut = null
      this.cutPreview.detach()
      this.applyClip()
      return
    }
    // A plane pushed back by the app while a drag runs would undo the drag; the release reports the result.
    if (this.cutDrag) return
    const keep = cut.keep ?? 'both'
    const reattach = this.cut?.entry !== entry || this.cut.keep !== keep
    this.cut = { entry, point: [...cut.point], normal: unit(cut.normal), keep, place: cut.placeConnectors === true }
    if (reattach) this.syncCutPreview()
    else this.cutPreview.setPlane(this.cut.point, this.cut.normal, this.stage.bedRoot.matrixWorld)
    this.invalidate()
  }

  private syncCutPreview(): void {
    const c = this.cut
    if (!c) return
    this.cutPreview.attach(c.entry, c.keep)
    this.stage.bedRoot.updateMatrixWorld(true)
    this.cutPreview.setPlane(c.point, c.normal, this.stage.bedRoot.matrixWorld)
    this.renderer.localClippingEnabled = true
  }

  private updateCutGizmo(): void {
    const c = this.mode === 'prepare' ? this.cut : null
    this.cutGizmo.group.visible = !!c
    this.cutRings.show(!!c)
    if (!c) return
    const r = this.ringLayout([c.entry]).radius
    this.cutGizmo.place(c.point, c.normal, r, this.mmPerPx(c.point))
    const g = this.cutDrag?.kind === 'tilt' ? this.cutDrag : null
    const { u, v } = tiltAxes(g ? g.normal0 : c.normal)
    this.cutRings.place('u', c.point, u, r * 0.8)
    this.cutRings.place('v', c.point, v, r * 0.8)
  }

  /** What of the cut gizmo a ray points at: a tilt ring, the grabber or the plane. */
  private cutUnder(ray: Raycaster): 'u' | 'v' | 'grabber' | 'plane' | null {
    const c = this.mode === 'prepare' ? this.cut : null
    if (!c) return null
    this.updateCutGizmo()
    this.cutGizmo.group.updateMatrixWorld(true)
    if (ray.intersectObject(this.cutGizmo.grabber, false).length) return 'grabber'
    const { o, d } = this.bedRay(ray)
    const { u, v } = tiltAxes(c.normal)
    const ring = pickRing(o, d, c.point, [{ id: 'u' as const, axis: u }, { id: 'v' as const, axis: v }], this.ringLayout([c.entry]).radius * 0.8, 7 * this.mmPerPx(c.point))
    if (ring) return ring
    return ray.intersectObject(this.cutGizmo.quad, false).length ? 'plane' : null
  }

  private cutHover(ray: Raycaster): void {
    const part = this.cutUnder(ray)
    const a = this.cutRings.setHover(part === 'u' || part === 'v' ? part : null)
    const b = this.cutGizmo.setHot(part === 'grabber' || part === 'plane' ? part : null)
    if (a || b) {
      this.canvas.style.cursor = part ? 'pointer' : ''
      this.invalidate()
    }
  }

  private cutDown(ray: Raycaster, e: PointerEvent): boolean {
    const c = this.cut
    const part = c ? this.cutUnder(ray) : null
    if (!c || !part) return false
    const { o, d } = this.bedRay(ray)
    // Placing connectors: a click on the plane says where, and the plane stays put.
    if (c.place && part === 'plane') {
      const n = c.normal
      const den = n[0] * d[0] + n[1] * d[1] + n[2] * d[2]
      if (Math.abs(den) < 1e-9) return true
      const t = (n[0] * (c.point[0] - o[0]) + n[1] * (c.point[1] - o[1]) + n[2] * (c.point[2] - o[2])) / den
      this.emit('cutconnector', { objectId: c.entry.id, point: [o[0] + d[0] * t, o[1] + d[1] * t, o[2] + d[2] * t] })
      return true
    }
    if (part === 'u' || part === 'v') {
      const axis = tiltAxes(c.normal)[part]
      this.cutDrag = { ...this.ringStart(o, d, c.point, axis, this.ringLayout([c.entry]).radius * 0.8, e), kind: 'tilt', ring: part, normal0: c.normal }
      this.cutRings.setActive(part)
      this.showGizmoLabel(e.clientX, e.clientY, 'Tilt 0°')
    } else {
      const b = this.localBox(c.entry)
      const extent = extentAlong(b.min.toArray() as V3, b.max.toArray() as V3, c.entry.group.matrix.elements, c.point, c.normal)
      const px = this.mmPerPx(c.point)
      // Along the normal by the ray's nearest point; when the normal points at the camera, by the cursor's height on screen.
      const s0 = this.toScreen(c.point)
      const s1 = this.toScreen([c.point[0] + c.normal[0] * 10, c.point[1] + c.normal[1] * 10, c.point[2] + c.normal[2] * 10])
      const visible = Math.hypot(s1[0] - s0[0], s1[1] - s0[1]) * px > 2.5
      const t0 = visible ? nearestOnLine(o, d, c.point, c.normal) : null
      this.cutDrag = { kind: 'move', point0: c.point, extent, t0, mmPerPx: px, x0: e.clientX, y0: e.clientY }
      this.cutGizmo.setHot(part)
      this.showGizmoLabel(e.clientX, e.clientY, 'Moved 0.0 mm')
    }
    this.controls.enabled = false
    this.invalidate()
    return true
  }

  private cutMove(ray: Raycaster, e: PointerEvent): void {
    const c = this.cut
    const g = this.cutDrag
    if (!c || !g) return
    const mods = { shift: e.shiftKey, ctrl: e.ctrlKey || e.metaKey, alt: e.altKey }
    if (g.kind === 'move') {
      let t: number
      if (g.t0 !== null) {
        const { o, d } = this.bedRay(ray)
        const now = nearestOnLine(o, d, g.point0, c.normal)
        if (now === null) return
        t = now - g.t0
      } else t = (g.y0 - e.clientY) * g.mmPerPx
      // The cut snaps with the rotate key for both moves and tilts, so one key works on every look.
      const mv = this.controlsMap.gizmo.move
      if (this.modDown(this.controlsMap.gizmo.rotate.snapKey, mods)) t = Math.round(t / mv.snapStepMm) * mv.snapStepMm
      c.point = movePlane(g.point0, c.normal, t, g.extent)
      const moved = (c.point[0] - g.point0[0]) * c.normal[0] + (c.point[1] - g.point0[1]) * c.normal[1] + (c.point[2] - g.point0[2]) * c.normal[2]
      this.setGizmoLabel(`Moved ${moved.toFixed(1)} mm`)
    } else {
      g.angle = this.ringAngle(g, ray, e)
      const rb = this.controlsMap.gizmo.rotate
      const snapped = this.modDown(rb.snapKey, mods)
      const a = snapped ? snapAngle(g.angle, rb.snapStepDeg) : g.angle
      c.normal = unit(turnVector(g.normal0, g.dir, a))
      this.cutRings.sweep(g.center, g.dir, g.from, a, g.radius)
      const deg = (a * 180) / Math.PI
      this.setGizmoLabel(`Tilt ${snapped ? Math.round(deg) : deg.toFixed(1)}°`)
    }
    this.cutPreview.setPlane(c.point, c.normal, this.stage.bedRoot.matrixWorld)
    this.emit('cutplane', { objectId: c.entry.id, point: [...c.point], normal: [...c.normal], final: false })
    this.invalidate()
  }

  private cutEnd(cancel: boolean): void {
    const g = this.cutDrag
    const c = this.cut
    if (!g) return
    this.cutDrag = null
    this.cutRings.setActive(null)
    this.cutGizmo.setHot(null)
    this.controls.enabled = true
    this.hideGizmoLabel()
    if (!c) return
    if (cancel) {
      if (g.kind === 'move') c.point = g.point0
      else c.normal = g.normal0
      this.cutPreview.setPlane(c.point, c.normal, this.stage.bedRoot.matrixWorld)
    } else this.emit('cutplane', { objectId: c.entry.id, point: [...c.point], normal: [...c.normal], final: true })
    this.invalidate()
  }

  cutHandles(): { grabber: [number, number]; u: [number, number]; v: [number, number] } | null {
    const c = this.mode === 'prepare' ? this.cut : null
    if (!c) return null
    const r = this.ringLayout([c.entry]).radius
    const { u, v } = tiltAxes(c.normal)
    const rc = this.canvas.getBoundingClientRect()
    const at = (p: V3): [number, number] => {
      const s = this.toScreen(p)
      return [s[0] - rc.left, s[1] - rc.top]
    }
    const on = (a: V3, k: number): V3 => [c.point[0] + a[0] * k, c.point[1] + a[1] * k, c.point[2] + a[2] * k]
    // Each ring's point a quarter turn from the other ring's axis, so the two lie apart on screen.
    return { grabber: at(on(c.normal, r * 0.6)), u: at(on(v, r * 0.8)), v: at(on(u, r * 0.8)) }
  }

  // ---------- push and pull ----------

  setPush(push: PushSpec | null): void {
    this.holdExplode('push', push !== null)
    const before = this.push
    this.push = push
    if (!push) {
      if (this.pushDrag) this.pushEnd(true)
      this.pushView.setPrism(null, null)
      this.pushView.group.visible = false
      if (before) this.invalidate()
      return
    }
    const f = push.face
    if (push.prism !== before?.prism || f !== before?.face) this.pushView.setPrism(f ? (push.prism ?? null) : null, f ? { point: [...f.point], normal: [...f.normal] } : null)
    // While a drag runs the view owns the distance; the app's copy may lag a frame behind.
    const g = this.pushDrag
    this.pushView.setDistance(g?.started && f && g.objectId === f.objectId ? g.d : push.distanceMm)
    this.invalidate()
  }

  /** Whether a bed point and normal lie on the picked push face. */
  private onPushFace(objectId: string, point: V3, normal: V3): boolean {
    const sel = this.push?.face
    if (!sel || sel.objectId !== objectId || dot3(sel.normal, normal) < 0.9999) return false
    return Math.abs(dot3([point[0] - sel.point[0], point[1] - sel.point[1], point[2] - sel.point[2]], sel.normal)) < 0.01
  }

  /** A press on a flat face with the push tool: the drag starts once the cursor moves a few pixels, so a click still picks. */
  private pushDown(e: PointerEvent, p: PickHit | null): boolean {
    const f = p ? this.faceFromHit(p) : null
    if (!p || !f || this.mode !== 'prepare') return false
    let point = f.pick.point as V3
    let normal = f.pick.normal as V3
    let d0 = 0
    const sel = this.push?.face
    // The face already picked keeps its distance, so a second drag goes on from the first.
    if (sel && this.onPushFace(p.entry.id, point, normal)) {
      point = [...sel.point]
      normal = [...sel.normal]
      d0 = this.push?.distanceMm ?? 0
    }
    const px = this.mmPerPx(point)
    const s0 = this.toScreen(point)
    const s1 = this.toScreen([point[0] + normal[0] * 10, point[1] + normal[1] * 10, point[2] + normal[2] * 10])
    // Along the normal by the ray's nearest point; when the normal points at the camera, by the cursor's height on screen.
    const visible = Math.hypot(s1[0] - s0[0], s1[1] - s0[1]) * px > 2.5
    const { o, d } = this.bedRayAt(e)
    const t0 = visible ? nearestOnLine(o, d, point, normal) : null
    this.pushDrag = { started: false, objectId: p.entry.id, partIndex: p.part, triangle: p.face, point, normal, d0, d: d0, snapped: false, t0, mmPerPx: px, x0: e.clientX, y0: e.clientY }
    this.controls.enabled = false
    return true
  }

  private pushMove(e: PointerEvent): void {
    const g = this.pushDrag
    if (!g) return
    if (!g.started) {
      if (Math.hypot(e.clientX - g.x0, e.clientY - g.y0) < 4) return
      g.started = true
      // A face other than the picked one: its prism comes from the app once it has picked that face.
      if (!this.onPushFace(g.objectId, g.point, g.normal)) this.pushView.setPrism(null, null)
      this.showGizmoLabel(e.clientX, e.clientY, pushLabel(g.d))
      this.emitPush('start', g)
    }
    let t: number
    if (g.t0 !== null) {
      const { o, d } = this.bedRayAt(e)
      const now = nearestOnLine(o, d, g.point, g.normal)
      if (now === null) return
      t = now - g.t0
    } else t = (g.y0 - e.clientY) * g.mmPerPx
    g.snapped = this.modDown(this.controlsMap.gizmo.rotate.snapKey, { shift: e.shiftKey, ctrl: e.ctrlKey || e.metaKey, alt: e.altKey })
    // The rotate snap key rounds to whole millimeters, as it rounds a turn to 15 degrees.
    g.d = g.snapped ? Math.round(g.d0 + t) : Math.round((g.d0 + t) * 100) / 100
    this.pushView.setDistance(g.d)
    this.setGizmoLabel(pushLabel(g.d))
    this.emitPush('move', g)
    this.invalidate()
  }

  /** Ends a push drag. Returns false when the press never became a drag, so the release counts as a click. */
  private pushEnd(cancel: boolean): boolean {
    const g = this.pushDrag
    if (!g) return false
    this.pushDrag = null
    this.controls.enabled = true
    if (!g.started) return false
    this.hideGizmoLabel()
    if (cancel) {
      g.d = g.d0
      this.pushView.setDistance(g.d0)
      this.emitPush('cancel', g)
    } else this.emitPush('end', g)
    this.invalidate()
    return true
  }

  private emitPush(phase: PushEvent['phase'], g: NonNullable<ViewportImpl['pushDrag']>): void {
    this.emit('push', { phase, objectId: g.objectId, partIndex: g.partIndex, triangle: g.triangle, point: [...g.point], normal: [...g.normal], distanceMm: g.d, snapped: g.snapped })
  }

  /** The ray under a client point, in bed coordinates. */
  private bedRayAt(e: { clientX: number; clientY: number }): { o: V3; d: V3 } {
    const r = this.canvas.getBoundingClientRect()
    this.tmpRay.setFromCamera(new Vector2(((e.clientX - r.left) / r.width) * 2 - 1, (-(e.clientY - r.top) / r.height) * 2 + 1), this.camera)
    return this.bedRay(this.tmpRay)
  }

  // ---------- sketch ----------

  setSketch(scene: SketchScene | null): void {
    this.holdExplode('sketch', scene !== null)
    if (!scene && !this.sketchLayer.scene) return
    if (!scene) this.sketchDrag = null
    this.sketchLayer.set(scene)
    this.invalidate()
  }

  setFinishedSketches(scenes: readonly FinishedSketch[]): void {
    if (!scenes.length && !this.finishedLayers.length) return
    this.finishedScenes = scenes
    if (this.sketchHover !== null && !scenes.some((s) => s.id === this.sketchHover)) this.sketchHover = null
    this.drawFinished()
  }

  setSketchPicking(on: boolean): void {
    if (on === this.sketchPicking) return
    this.sketchPicking = on
    if (!on && this.sketchHover !== null) {
      this.sketchHover = null
      this.canvas.style.cursor = ''
      this.drawFinished()
    }
  }

  /** The finished sketches as layers: a picked one in the selected tone with its mark, the hovered one in the hover tone. */
  private drawFinished(): void {
    for (const l of this.finishedLayers) {
      l.group.removeFromParent()
      l.dispose()
    }
    this.finishedLayers = this.finishedScenes.map((s) => {
      const l = new SketchLayer()
      l.setLight(this.sketchLight, this.theme.glyphs)
      const tone = s.mark !== undefined ? ('selected' as const) : s.id !== undefined && s.id === this.sketchHover ? ('hover' as const) : null
      const paths = tone ? s.paths.map((p) => ({ ...p, tone })) : s.paths
      const tags = s.mark !== undefined ? [{ at: tagSpot(s), text: s.mark }] : []
      l.set({ frame: s.frame, paths, handles: [], ...(s.profiles ? { profiles: s.profiles } : {}), ...(tags.length ? { tags } : {}) })
      this.finished.add(l.group)
      return l
    })
    this.invalidate()
  }

  frameSketches(opts: { coverTopPx?: number; coverBottomPx?: number; animate?: boolean } = {}): void {
    if (this.cameraHeld) return
    const box = new Box3()
    const m = this.stage.bedMatrix()
    const v = new Vector3()
    for (const s of this.finishedScenes) {
      if (s.id === undefined) continue
      for (const p of s.paths) for (const q of p.points) box.expandByPoint(v.set(...fromPlane(s.frame, q)).applyMatrix4(m))
    }
    if (box.isEmpty()) return
    const W = Math.max(1, this.width)
    const H = Math.max(1, this.height)
    // a sketch picked later shows its mark up and to the right of its drawing: room for the widest one there is
    // ("Profile"), or a wider one already drawn, is kept clear above and to the right of the drawing
    const tags = this.finishedLayers.flatMap((l) => l.tagBoxes(() => [0, 0]))
    const markW = Math.max(MARK_ROOM_PX, ...tags.map((t) => t.right - t.left)) + 4
    const markH = TAG_PX + 4
    // the clear band: below what floats over the view's top, above what covers its bottom (a phone's tool sheet)
    const top = Math.max(0, opts.coverTopPx ?? 0) + markH
    const bottom = Math.max(0, opts.coverBottomPx ?? 0)
    const bandH = Math.max(H * 0.2, H - top - bottom)
    const bandW = Math.max(W * 0.4, W - markW)
    const free = this.rig.free
    this.rig.free = { fw: free.fw * (bandW / W), fh: free.fh * (bandH / H) }
    const pose = this.rig.framed(box)
    this.rig.free = free
    // then moved so the drawing sits in the middle of that band: down by half of what the top takes more than the
    // bottom, and left by half the marks' room
    const dist = pose.pos.distanceTo(pose.target)
    const perPx = (2 * dist * Math.tan((this.camera.fov * Math.PI) / 360)) / H
    const up = new Vector3(0, 1, 0).applyQuaternion(this.camera.quaternion).multiplyScalar(((bottom - top) / 2) * perPx)
    const right = new Vector3(1, 0, 0).applyQuaternion(this.camera.quaternion).multiplyScalar((markW / 2) * perPx)
    pose.pos.sub(up).add(right)
    pose.target.sub(up).add(right)
    this.rig.preset = null
    this.rig.go(pose, opts.animate ?? true, performance.now())
    this.invalidate()
  }

  /**
   * Where the pickable finished sketches are on screen, in client pixels: each one's drawing, and its mark when it has
   * one. For checks that they sit clear of what floats over the view.
   */
  finishedBoxes(): { id: string; drawing: { left: number; top: number; right: number; bottom: number }; mark: { left: number; top: number; right: number; bottom: number } | null }[] {
    const r = this.canvas.getBoundingClientRect()
    const m = this.stage.bedMatrix()
    const v = new Vector3()
    const px = (f: SketchScene['frame'], q: V2): [number, number] => {
      v.set(...fromPlane(f, q)).applyMatrix4(m).project(this.camera)
      return [r.left + ((v.x + 1) / 2) * r.width, r.top + ((1 - v.y) / 2) * r.height]
    }
    return this.finishedScenes.flatMap((s, i) => {
      if (s.id === undefined) return []
      const pts = s.paths.flatMap((p) => p.points.map((q) => px(s.frame, q)))
      if (!pts.length) return []
      const drawing = { left: Math.min(...pts.map((p) => p[0])), top: Math.min(...pts.map((p) => p[1])), right: Math.max(...pts.map((p) => p[0])), bottom: Math.max(...pts.map((p) => p[1])) }
      const mark = this.finishedLayers[i]?.tagBoxes((q) => px(s.frame, q))[0] ?? null
      return [{ id: s.id, drawing, mark }]
    })
  }

  /** The pickable finished sketch under a client point: on its lines within a few pixels, or inside its closed shape. */
  private finishedAt(e: { clientX: number; clientY: number }): string | null {
    if (!this.sketchPicking || !this.finishedScenes.length) return null
    const r = this.canvas.getBoundingClientRect()
    const m = this.stage.bedMatrix()
    const v = new Vector3()
    const px = (f: SketchScene['frame'], q: V2): [number, number] => {
      v.set(...fromPlane(f, q)).applyMatrix4(m).project(this.camera)
      return [r.left + ((v.x + 1) / 2) * r.width, r.top + ((1 - v.y) / 2) * r.height]
    }
    const x = e.clientX
    const y = e.clientY
    let best: { id: string; d: number } | null = null
    for (const s of this.finishedScenes) {
      if (s.id === undefined) continue
      let d = Infinity
      for (const p of s.paths) {
        const pts = p.points.map((q) => px(s.frame, q))
        const n = pts.length
        for (let i = 0; i + 1 < n + (p.closed ? 1 : 0); i++) d = Math.min(d, segDistance(x, y, pts[i]!, pts[(i + 1) % n]!))
      }
      // a click inside a closed shape picks it too, a little behind a click on a line
      for (const ring of s.profiles ?? []) if (ring.length > 2 && inside(x, y, ring.map((q) => px(s.frame, q)))) d = Math.min(d, SKETCH_PICK_PX * 0.75)
      if (d <= SKETCH_PICK_PX && (!best || d < best.d)) best = { id: s.id, d }
    }
    return best?.id ?? null
  }

  /** Hover over finished sketches while a tool picks them: the one under the pointer takes the hover tone. */
  private hoverFinished(e: { clientX: number; clientY: number } | null): void {
    const id = e ? this.finishedAt(e) : null
    if (id === this.sketchHover) return
    this.sketchHover = id
    this.canvas.style.cursor = id ? 'pointer' : ''
    this.drawFinished()
  }

  setSection(section: { point: V3; normal: V3 } | null): void {
    if (!section && !this.section) return
    if (section) {
      // three clips the side a plane's normal points away from: flip it so the side `normal` points to goes
      const m = this.stage.bedMatrix()
      const p = new Vector3(...section.point).applyMatrix4(m)
      const n = new Vector3(...section.normal).transformDirection(m).negate()
      this.section = new Plane().setFromNormalAndCoplanarPoint(n, p)
    } else this.section = null
    this.applyClip()
  }

  setSketchCursor(cursor: SketchCursor | null): void {
    if (!this.sketchLayer.scene) return
    this.sketchLayer.cursor(cursor)
    this.invalidate()
  }

  /**
   * Create Sketch's origin planes, at least `sizeMm` across through `center` (bed coordinates), or null to hide them.
   * They grow past the plate's models, so every plane has an edge to click and its name's corner clears them.
   */
  setOriginPlanes(o: { center: V3; sizeMm: number } | null): void {
    let size = o?.sizeMm ?? 0
    if (o) {
      const inv = this.stage.bedMatrix().invert()
      const box = new Box3()
      for (const e of this.objects.values()) for (const p of e.parts) box.expandByObject(p.mesh)
      if (!box.isEmpty()) {
        const lo = box.min.applyMatrix4(inv)
        const hi = box.max.applyMatrix4(inv)
        const reach = Math.max(...[0, 1, 2].map((i) => Math.max(Math.abs(lo.getComponent(i) - o.center[i]!), Math.abs(hi.getComponent(i) - o.center[i]!))))
        size = Math.max(size, reach * 2.3)
      }
    }
    if (this.originPlanes.set(o && { ...o, sizeMm: size })) this.invalidate()
  }

  private sketchOn(): boolean {
    return this.sketchLayer.scene !== null && this.tool === 'probe' && this.mode === 'prepare'
  }

  /** The cursor on the sketch plane, or null when the ray misses it. */
  private sketchAt(e: { clientX: number; clientY: number }): V2 | null {
    const s = this.sketchLayer.scene
    if (!s) return null
    const { o, d } = this.bedRayAt(e)
    return rayOnPlane(s.frame, o, d)
  }

  private sketchEvent(kind: SketchEvent['kind'], e: { clientX: number; clientY: number; shiftKey: boolean; altKey: boolean; ctrlKey: boolean; metaKey: boolean }, handle?: number): void {
    const s = this.sketchLayer.scene
    const at = s ? this.sketchAt(e) : null
    if (!s || !at) return
    const mark = kind === 'hover' || kind === 'click' ? this.sketchLayer.markAt((p) => this.toScreen(fromPlane(s.frame, p)), [e.clientX, e.clientY]) : null
    this.emit('sketch', { kind, at, ...(handle !== undefined ? { handle } : {}), mmPerPx: this.mmPerPx(fromPlane(s.frame, at)), screen: [e.clientX, e.clientY], shift: e.shiftKey, alt: e.altKey, ctrl: e.ctrlKey || e.metaKey, ...(mark ? { mark } : {}) })
  }

  lookAtPlane(point: V3, normal: V3, radiusMm: number, opts: { animate?: boolean } = {}): void {
    const m = this.stage.bedMatrix()
    const target = new Vector3(...point).applyMatrix4(m)
    const dir = new Vector3(...normal).transformDirection(m)
    // Straight down the camera's up axis the orbit has no heading; a hair of tilt keeps the bed's front at the bottom.
    if (Math.abs(dir.y) > 0.9995) dir.z += 0.0008
    dir.normalize()
    const cam = this.camera
    const fov = (cam.fov * Math.PI) / 180
    const fovH = 2 * Math.atan(Math.tan(fov / 2) * cam.aspect)
    const dist = Math.max(radiusMm, 5) / Math.sin(Math.min(fov, fovH) / 2)
    this.rig.preset = null
    this.rig.go({ pos: target.clone().addScaledVector(dir, dist), target }, opts.animate ?? true, performance.now())
    this.invalidate()
  }

  // ---------- kept dimensions ----------

  setDimensions(marks: readonly DimensionMark[]): void {
    if (this.dims.set(marks)) this.invalidate()
  }

  setPaintSettings(settings: Partial<PaintSettings>): void {
    this.painter.update(settings)
  }

  getPaintSettings(): PaintSettings {
    return { ...this.painter.settings, heightRangeMm: [...this.painter.settings.heightRangeMm] }
  }

  setPaintColors(colors: readonly string[]): void {
    this.painter.setColors(colors)
  }

  getPaintData(objectId: string, partIndex: number, layer: PaintLayer): Record<number, string> {
    return this.painter.getData(objectId, partIndex, layer)
  }

  setPaintData(objectId: string, partIndex: number, layer: PaintLayer, texts: Record<number, string> | null): number[] {
    return this.painter.setData(objectId, partIndex, layer, texts)
  }

  applyPaintEdits(objectId: string, partIndex: number, layer: PaintLayer, edits: readonly { triangle: number; text: string | null }[]): void {
    this.painter.applyEdits(objectId, partIndex, layer, edits)
  }

  performGapFill(objectId: string): void {
    const o = this.objects.get(objectId)
    if (o) this.painter.performGapFill(o)
  }

  paintHeightRange(objectId: string, range?: [number, number]): void {
    const o = this.objects.get(objectId)
    if (o) this.painter.paintHeightRange(o, range)
  }

  /**
   * Paint tool pointer down. The buttons and keys come from the preset's paint bindings: the left button paints the chosen
   * state (an enforcer on the seam and support layers); the right button paints a blocker on those layers, and on the color layer
   * either the second brush color or nothing (left to the camera), as the look says; the erase key erases. Returns true when the
   * press belongs to the paint tool.
   */
  private paintDown(e: PointerEvent, hit: PickHit): boolean {
    const pb = this.controlsMap.gizmo.paint
    const held = { shift: e.shiftKey, ctrl: e.ctrlKey || e.metaKey, alt: e.altKey }
    // Any modifier other than the erase key belongs to the camera.
    for (const k of ['shift', 'ctrl', 'alt'] as const) if (held[k] && k !== pb.eraseKey) return false
    if (this.spaceDown) return false
    const settings = this.painter.settings
    if (settings.tool === 'gap') return false
    const layer = settings.layer
    let state: number | undefined
    let button: 'left' | 'right' = 'left'
    // Fuzzy skin has one painted state: the right button takes it off.
    let rightErases = false
    if (e.button === 2) {
      button = 'right'
      if (layer === 'fuzzy') rightErases = true
      else if (layer !== 'color') state = 2
      else if (pb.colorRightButton === 'second-state') state = settings.secondState
      else return false
    } else if (e.button === 0) {
      if (layer !== 'color') state = 1
    } else return false
    const h: PaintHit = { entry: hit.entry, part: hit.part, point: hit.point, dir: hit.dir, face: hit.face }
    this.painter.begin(hit.entry, hit.part, { erase: rightErases || (pb.eraseKey !== null && held[pb.eraseKey]), button, ...(state !== undefined ? { state } : {}) })
    this.painter.apply(h)
    this.painting = { x: e.clientX, y: e.clientY, pointerId: e.pointerId }
    this.controls.enabled = false
    this.canvas.setPointerCapture(e.pointerId)
    return true
  }

  private paintMove(e: PointerEvent, pick: (p: { clientX: number; clientY: number }) => PickHit | null): void {
    const s = this.painter.settings
    const last = this.painting
    if (!last) {
      const h = pick(e)
      this.painter.setCursor(h ? { entry: h.entry, part: h.part, point: h.point, dir: h.dir, face: h.face } : null, h?.dir ?? new Vector3(0, 0, -1))
      return
    }
    if (s.tool !== 'brush' && s.tool !== 'height' && s.tool !== 'triangle') return
    // Walk from the last pointer position in small steps so a fast drag leaves no gaps.
    const dist = Math.hypot(e.clientX - last.x, e.clientY - last.y)
    const steps = Math.max(1, Math.ceil(dist / 6))
    for (let i = 1; i <= steps; i++) {
      const x = last.x + ((e.clientX - last.x) * i) / steps
      const y = last.y + ((e.clientY - last.y) * i) / steps
      const h = pick({ clientX: x, clientY: y })
      if (h) {
        this.painter.apply({ entry: h.entry, part: h.part, point: h.point, dir: h.dir, face: h.face })
        this.painter.setCursor({ entry: h.entry, part: h.part, point: h.point, dir: h.dir, face: h.face }, h.dir)
      }
    }
    last.x = e.clientX
    last.y = e.clientY
  }

  pickFace(clientX: number, clientY: number): FacePick | null {
    if (this.mode !== 'prepare') return null
    const p = this.pickFn({ clientX, clientY })
    return p ? (this.faceFromHit(p)?.pick ?? null) : null
  }

  private faceFromHit(p: PickHit): { pick: FacePick; triangles: number[] } | null {
    const src = p.entry.parts[p.part]?.mesh.userData.source as { positions: Float32Array; indices: Uint32Array | Uint16Array } | undefined
    if (!src || p.face < 0) return null
    const patch = facePatch(src.positions, src.indices, p.face)
    if (!patch) return null
    const n = new Vector3(...patch.normal).applyMatrix3(new Matrix3().getNormalMatrix(p.entry.group.matrix)).normalize()
    const c = this.bedBox(p.entry).getCenter(new Vector3())
    return {
      pick: { objectId: p.entry.id, partIndex: p.part, normal: [n.x, n.y, n.z], centerBed: [c.x, c.y, c.z], areaMm2: patch.areaMm2, point: this.worldToBed(p.point) },
      triangles: patch.triangles,
    }
  }

  /** The face around a triangle as lay on face takes it, for a face picked in Model; null when there is none. */
  facePickAt(objectId: string, partIndex: number, triangle: number): FacePick | null {
    const entry = this.objects.get(objectId)
    if (!entry) return null
    return this.faceFromHit({ entry, part: partIndex, face: triangle, point: new Vector3(), drawn: new Vector3(), dir: new Vector3() })?.pick ?? null
  }

  /** Highlights the face patch under the cursor (tool `face`). Null clears it. */
  private hoverFace(p: PickHit | null): void {
    const f = p ? this.faceFromHit(p) : null
    const key = f && p ? `${p.entry.id}:${p.part}:${Math.min(...f.triangles)}:${f.triangles.length}` : ''
    if (key === this.faceKey) return
    this.faceKey = key
    if (this.faceOverlay) {
      this.faceOverlay.removeFromParent()
      this.faceOverlay.geometry.dispose()
      this.faceOverlay = null
    }
    if (f && p) {
      const mesh = p.entry.parts[p.part]?.mesh
      const src = mesh?.userData.source as { positions: Float32Array; indices: Uint32Array | Uint16Array } | undefined
      if (mesh && src) {
        const pos = new Float32Array(f.triangles.length * 9)
        f.triangles.forEach((t, k) => {
          for (let v = 0; v < 3; v++) {
            const vi = 3 * (src.indices[3 * t + v] ?? 0)
            for (let a = 0; a < 3; a++) pos[9 * k + 3 * v + a] = src.positions[vi + a] ?? 0
          }
        })
        const g = new BufferGeometry()
        g.setAttribute('position', new BufferAttribute(pos, 3))
        const m = new MeshBasicMaterial({ color: new Color(this.faceColor), transparent: true, opacity: 0.6, depthWrite: false, polygonOffset: true, polygonOffsetFactor: -2, polygonOffsetUnits: -8, toneMapped: false })
        const o = new Mesh(g, m)
        o.raycast = () => {}
        o.renderOrder = 3
        mesh.add(o)
        this.faceOverlay = o
      }
    }
    this.emit('facehover', f?.pick ?? null)
    this.invalidate()
  }

  // ---------- camera ----------

  /**
   * What the camera frames: the toolpaths in preview, else the selection, else every object, else the whole plate.
   * `whole` leaves the selection out.
   */
  private framingBox(whole = false): Box3 {
    const box = new Box3()
    this.stage.scene.updateMatrixWorld(true)
    const sel = this.selection.map((id) => this.objects.get(id)).filter((o): o is ObjectEntry => !!o)
    if (this.mode === 'preview') {
      const b = this.toolpaths.bounds()
      if (b) {
        const m = this.stage.previewRoot.matrixWorld
        box.expandByPoint(new Vector3(...b.min).applyMatrix4(m))
        box.expandByPoint(new Vector3(...b.max).applyMatrix4(m))
      }
    }
    if (box.isEmpty()) {
      const list = sel.length && !whole ? sel : [...this.objects.values()]
      for (const o of list) box.expandByObject(o.group)
    }
    // an empty plate frames its outline, so Model's first-open reveal, which runs round it, plays in view
    if (box.isEmpty()) box.setFromCenterAndSize(new Vector3(), new Vector3(this.stage.bed.widthMm, 0, this.stage.bed.depthMm))
    return box
  }

  view(preset: ViewPreset, opts: { animate?: boolean; durationMs?: number } = {}): void {
    if (this.cameraHeld) return
    const bed = this.stage.bed
    // the CAD looks show the design: its straight views frame the model, as Slice's frame the bed
    this.rig.frameModel = isCad(this.renderMode)
    // a straight view of the design frames the whole design, whatever is picked, so the view it gives does not depend
    // on the last part added or clicked (Fit and Isometric frame the pick)
    const whole = this.rig.frameModel && STRAIGHT_VIEWS.has(preset)
    const pose = this.rig.presetPose(preset, this.framingBox(whole), Math.max(bed.widthMm, bed.depthMm))
    this.rig.preset = preset
    this.rig.go(pose, opts.animate ?? false, performance.now(), opts.durationMs)
    this.invalidate()
  }

  zoomToSelection(opts: { animate?: boolean } = {}): void {
    const box = new Box3()
    this.stage.scene.updateMatrixWorld(true)
    const sel = this.selection.map((id) => this.objects.get(id)).filter((o): o is ObjectEntry => !!o)
    for (const o of sel.length ? sel : [...this.objects.values()]) box.expandByObject(o.group)
    if (box.isEmpty()) return this.view('bed', opts)
    this.frameBox(box, opts.animate ?? true)
  }

  /** Frames the selection (every object with none) from the current angle, with room around it. */
  frameSelection(opts: { animate?: boolean } = {}): void {
    if (this.cameraHeld) return
    const box = this.selectionBox()
    if (box.isEmpty()) return
    this.rig.preset = null
    this.rig.go(this.rig.framed(box), opts.animate ?? true, performance.now())
    this.invalidate()
  }

  /**
   * Frames the selection as frameSelection does, but only when some of it is off screen or under an overlay; a
   * selection already in view leaves the camera where it is. Answers whether the camera moved.
   */
  showSelection(opts: { animate?: boolean; keepZoom?: boolean } = {}): boolean {
    if (this.selection.length === 0 || this.cameraHeld) return false
    const box = this.selectionBox()
    if (box.isEmpty()) return false
    // with keepZoom, judged where the camera is going when it is on its way somewhere
    const m = opts.keepZoom ? this.rig.move : null
    const pos = (m?.toPos ?? this.camera.position).clone()
    const target = (m?.toTarget ?? this.controls.target).clone()
    if (this.inViewFrom(pos, target, box)) return false
    if (!opts.keepZoom) {
      this.frameSelection(opts)
      return true
    }
    // the same distance and angle, moved sideways to look at the selection
    const d = box.getCenter(new Vector3()).sub(target)
    this.rig.preset = null
    this.rig.go({ pos: pos.add(d), target: target.add(d) }, opts.animate ?? true, performance.now())
    this.invalidate()
    return true
  }

  /** Whether `box` would be in view with the camera at `pos` looking at `target`. */
  private inViewFrom(pos: Vector3, target: Vector3, box: Box3): boolean {
    const cam = this.camera
    const was = { pos: cam.position.clone(), q: cam.quaternion.clone() }
    cam.position.copy(pos)
    cam.lookAt(target)
    cam.updateMatrixWorld(true)
    try {
      return this.rig.inView(box)
    } finally {
      cam.position.copy(was.pos)
      cam.quaternion.copy(was.q)
      cam.updateMatrixWorld(true)
    }
  }

  /** The world box of the selected objects, of every object with none selected. */
  private selectionBox(): Box3 {
    const box = new Box3()
    this.stage.scene.updateMatrixWorld(true)
    const sel = this.selection.map((id) => this.objects.get(id)).filter((o): o is ObjectEntry => !!o)
    for (const o of sel.length ? sel : [...this.objects.values()]) box.expandByObject(o.group)
    return box
  }

  /**
   * Eases the camera so the bed point (x, y, z in mm) is at the center of the view, keeping the angle and zoom.
   * With the system's reduced motion setting on, or `animate: false`, the camera jumps.
   */
  focusBedPoint(x: number, y: number, z: number, opts: { animate?: boolean } = {}): void {
    const world = new Vector3(x, y, z).applyMatrix4(this.stage.bedMatrix())
    this.rig.preset = null
    this.rig.go(this.rig.centerOn(world), opts.animate ?? true, performance.now())
    this.invalidate()
  }

  zoomToBed(opts: { animate?: boolean } = {}): void {
    this.view('bed', { animate: opts.animate ?? true })
  }

  zoomBy(factor: number, opts: { animate?: boolean } = {}): void {
    this.rig.preset = null
    this.rig.go(this.rig.zoomed(factor), opts.animate ?? true, performance.now())
    this.invalidate()
  }

  setDragZoom(scale: number | null, durationMs = 240, shift?: readonly [number, number]): void {
    const now = performance.now()
    if (scale === null) {
      const from = this.dragZoomFrom
      this.dragZoomFrom = null
      if (from) this.rig.go(from, true, now, durationMs)
    } else {
      if (!(scale > 0) || scale > 1 || (scale === 1 && !shift)) return
      // the view the drag left: where the camera is going if it was on its way somewhere, else where it is
      const m = this.rig.move
      this.dragZoomFrom ??= m ? { pos: m.toPos.clone(), target: m.toTarget.clone() } : { pos: this.camera.position.clone(), target: this.controls.target.clone() }
      const t = this.dragZoomFrom.target
      const off = this.dragZoomFrom.pos.clone().sub(t).multiplyScalar(1 / scale)
      const pose = { pos: t.clone().add(off), target: t.clone() }
      const [sx, sy] = shift ?? [0, 0]
      if (sx || sy) {
        // a slide of the view by a screen distance at the eased out scale, as a pan by that much would (rig.panBy)
        const perPx = (2 * off.length() * Math.tan((this.camera.fov * Math.PI) / 360)) / Math.max(1, this.canvas.clientHeight)
        const right = new Vector3().setFromMatrixColumn(this.camera.matrixWorld, 0)
        const up = new Vector3().setFromMatrixColumn(this.camera.matrixWorld, 1)
        const d = right.multiplyScalar(-sx * perPx).addScaledVector(up, sy * perPx)
        pose.pos.add(d)
        pose.target.add(d)
      }
      this.rig.go(pose, true, now, durationMs)
    }
    this.invalidate()
  }

  /** Reframes the camera would make while held (keepCamera): a fresh plate or a selection keeps the framing. */
  private cameraHeld = 0

  keepCamera<T>(change: () => T): T {
    this.cameraHeld++
    try {
      return change()
    } finally {
      this.cameraHeld--
    }
  }

  setEdgeDrag(hook: EdgeDragHook | null): void {
    this.edgeHook = hook
  }

  cancelDrag(): boolean {
    const d = this.drag
    const a = this.arrowDrag
    if (!d && !a) return false
    if (d) {
      this.drag = null
      if (d.edge) this.edgeHook?.cancel()
      this.settleBack(d.group ?? new Map([[d.entry.id, d.start]]), true)
    }
    if (a) {
      // the arrow's own cancel puts the objects back; the hook hears once
      const followed = a.edge
      a.edge = null
      this.arrowEnd(true)
      if (followed) this.edgeHook?.cancel()
    }
    this.controls.enabled = true
    this.invalidate()
    return true
  }

  placeReadout(x: number, y: number): void {
    const el = this.gizmoLabel
    if (!el || el.style.display === 'none') return
    el.style.left = `${Math.round(x)}px`
    el.style.top = `${Math.round(y)}px`
  }

  /** The edge hook's payload for a move it follows. */
  private edgeInfo(t: EdgeTrack): EdgeDragInfo {
    return { ids: t.ids, box: { min: [...t.box.min], max: [...t.box.max] }, client: [...t.client], pointerType: t.pointerType, bed: { widthMm: this.stage.bed.widthMm, depthMm: this.stage.bed.depthMm } }
  }

  /** Starts the edge hook on a move drag once the pointer has gone a few pixels; null when there is no hook or it declined. */
  private moveEdge(d: Drag, e: { clientX: number; clientY: number }): EdgeTrack | null {
    if (d.edge !== undefined) return d.edge
    if (!this.edgeHook || d.kind !== 'move' || this.mode !== 'prepare' || !dragMayLeaveBed(d.pointerType, this.movable)) return (d.edge = null)
    if (Math.hypot(e.clientX - d.press[0], e.clientY - d.press[1]) < EDGE_START_PX) return null
    const tx = d.start[12] ?? 0
    const ty = d.start[13] ?? 0
    const track: EdgeTrack = {
      ids: d.group ? [...d.group.keys()] : [d.entry.id],
      starts: d.group ? new Map(d.group) : new Map([[d.entry.id, d.start.slice()]]),
      pointerType: d.pointerType,
      box: { min: [tx + d.rel.min[0], ty + d.rel.min[1]], max: [tx + d.rel.max[0], ty + d.rel.max[1]] },
      client: [e.clientX, e.clientY],
    }
    return (d.edge = this.edgeHook.start(this.edgeInfo(track)) ? track : null)
  }

  /** The same for a move arrow: only a finger on the X or Y arrow, as a phone moves a part only by its arrows. */
  private arrowEdge(g: NonNullable<ViewportImpl['arrowDrag']>, e: { clientX: number; clientY: number }): EdgeTrack | null {
    if (g.edge !== undefined) return g.edge
    if (!this.edgeHook || g.axis === 'z' || g.pointerType !== 'touch' || this.mode !== 'prepare') return (g.edge = null)
    if (Math.hypot(e.clientX - g.press[0], e.clientY - g.press[1]) < EDGE_START_PX) return null
    const ids = g.group ? [...g.group.keys()] : [g.entry.id]
    const track: EdgeTrack = {
      ids,
      starts: g.group ? new Map(g.group) : new Map([[g.entry.id, g.start.slice()]]),
      pointerType: g.pointerType,
      box: { min: [...g.box0.min], max: [...g.box0.max] },
      client: [e.clientX, e.clientY],
    }
    return (g.edge = this.edgeHook.start(this.edgeInfo(track)) ? track : null)
  }

  /**
   * A release the edge hook follows. A footprint all on the bed is a normal move (false: the caller reports it). Past
   * an edge the hook decides: the app took the objects to another plate, or they ease back to where they started.
   */
  private edgeRelease(t: EdgeTrack): boolean {
    const hook = this.edgeHook
    if (!hook) return false
    const bed = this.stage.bed
    const eps = 1e-6
    const onBed = t.box.min[0] >= -eps && t.box.min[1] >= -eps && t.box.max[0] <= bed.widthMm + eps && t.box.max[1] <= bed.depthMm + eps
    let verdict: 'commit' | 'back' = 'back'
    try {
      verdict = hook.end({ ...this.edgeInfo(t), onBed })
    } catch {
      verdict = 'back'
    }
    if (onBed) return false
    if (verdict === 'back') this.settleBack(t.starts, true)
    this.invalidate()
    return true
  }

  /** Puts objects back where a move started: eased with a small overshoot, or at once under reduced motion. */
  private settleBack(starts: ReadonlyMap<string, number[]>, animate: boolean): void {
    const moves: { o: ObjectEntry; from: number[]; to: number[] }[] = []
    for (const [id, to] of starts) {
      const o = this.objects.get(id)
      if (o) moves.push({ o, from: o.group.matrix.toArray(), to })
    }
    const put = (k: number): void => {
      for (const mv of moves) {
        const m = mv.to.slice()
        for (const i of [12, 13, 14]) m[i] = (mv.from[i] ?? 0) + ((mv.to[i] ?? 0) - (mv.from[i] ?? 0)) * k
        mv.o.group.matrix.fromArray(m)
        mv.o.group.matrixWorldNeedsUpdate = true
      }
    }
    if (!animate || reducedMotion() || !moves.length) {
      put(1)
      this.objectsMoved()
      return
    }
    let t0 = -1
    const anim = (now: number): boolean => {
      if (t0 < 0) t0 = now
      const k = Math.min(1, (now - t0) / 320)
      put(easeBack(k))
      if (k >= 1) {
        this.settleNow = null
        if (this.arrangeAnim === anim) this.arrangeAnim = null
        this.objectsMoved()
        return false
      }
      return true
    }
    this.arrangeAnim = anim
    // a press before it ends lands the objects first, so the next move starts from where they belong
    this.settleNow = () => {
      this.settleNow = null
      if (this.arrangeAnim === anim) this.arrangeAnim = null
      put(1)
      this.objectsMoved()
    }
    this.invalidate()
  }

  setProjection(projection: Projection): void {
    if (projection === this.projection) return
    const cam = this.camera
    const t = this.controls.target
    // Orthographic is a very long lens: a 1 degree field of view from far away, drawn identically to
    // a true orthographic camera to within a pixel, so AO, shadows and picking keep one code path.
    const from = cam.fov
    const to = projection === 'orthographic' ? ORTHO_FOV : this.perspFov
    if (projection === 'orthographic') this.perspFov = from
    const k = Math.tan((from * Math.PI) / 360) / Math.tan((to * Math.PI) / 360)
    cam.position.sub(t).multiplyScalar(k).add(t)
    cam.fov = to
    cam.updateProjectionMatrix()
    this.controls.minDistance *= k
    this.controls.maxDistance *= k
    this.rig.move = null
    this.projection = projection
    this.controls.update()
    this.cameraMoved = true
    this.invalidate()
    this.emit('camera', { preset: this.rig.preset })
  }

  getProjection(): Projection {
    return this.projection
  }

  toggleProjection(): Projection {
    this.setProjection(this.projection === 'orthographic' ? 'perspective' : 'orthographic')
    return this.projection
  }

  /** Animates the camera to frame a world-space box, keeping the view direction. */
  private frameBox(box: Box3, animate = true): void {
    const bed = this.stage.bed
    this.rig.preset = null
    this.rig.go(this.rig.presetPose('fit', box, Math.max(bed.widthMm, bed.depthMm)), animate, performance.now())
    this.invalidate()
  }

  private worldToBed(v: Vector3): [number, number, number] {
    const inv = this.stage.bedMatrix().invert()
    const b = v.clone().applyMatrix4(inv)
    return [b.x, b.y, b.z]
  }

  setTheme(theme?: ViewportTheme | UiThemeLike): void {
    const input = viewportThemeOf(theme)
    if (!input) return
    const t = resolveTheme(input.theme)
    this.theme = t
    setSharedBandColors(t.heatRamp[0] ?? '#4f6bed', t.heatRamp[Math.floor((t.heatRamp.length - 1) / 2)] ?? '#f1fa8c', t.heatRamp[Math.floor((t.heatRamp.length - 1) * 0.75)] ?? '#ffb86c')
    this.pipeline.setSceneColors(t.scene)
    this.pipeline.setSilhouetteColor(cadLook(t.scene.bgTop).edge)
    this.faceColor = t.scene.selection
    // Picked faces stand apart from the selected object's own tint, which is the selection color.
    this.pickColor = t.scene.liveLayer
    this.edgeMarks.setColor(t.scene.liveLayer)
    this.guides.setColor(t.scene.selection)
    this.brim.setColors(t.scene)
    this.cutRings.setColor('v', t.scene.selection)
    // the move, rotate and scale handles, and the cut plane's tilt rings' hot and outline colors
    this.gizmo.setColors(t.scene)
    this.moveArrows.setColors(t.scene)
    for (const [id, c] of Object.entries(axisRingColors(t.scene)) as [RingAxis, string][]) this.rotRings.setColor(id, c)
    this.rotRings.setHandleColors(t.scene)
    this.cutRings.setHandleColors(t.scene)
    this.sketchLayer.setAccent(t.scene.selection)
    this.opLook.setColors(t.scene.addPreview, t.scene.overhangRed, lightStudio(t.scene.bgTop))
    this.sketchLight = lightStudio(t.scene.bgTop)
    this.sketchLayer.setLight(this.sketchLight, t.glyphs)
    for (const l of this.finishedLayers) l.setLight(this.sketchLight, t.glyphs)
    this.planeInk = { fg: lightStudio(t.scene.bgTop) ? '#282a36' : '#f8f8f2', halo: t.scene.bgTop }
    this.originPlanes.setLight(lightStudio(t.scene.bgTop))
    this.originPlanes.setColor(t.scene.originPlane)
    this.stage.setSceneColors(t.scene)
    setSharedSceneColors(t.scene)
    this.mats.dispose()
    this.toolpaths.setTheme(t)
    this.strikes.setColors(t.scene.overhangRed, t.scene.overhangAmber)
    // On the light bed the overhang red reads at 2:1; the zones take a deeper red that keeps 3:1 (ui spec 5).
    this.clearance.setColors(lightStudio(t.scene.bgTop) ? CLEARANCE_RED_LIGHT : t.scene.overhangRed, lightStudio(t.scene.bgTop) ? '#4a4e63' : '#c9cfe2', t.scene.selection)
    this.pickRings.setColor(t.scene.selection, lightStudio(t.scene.bgTop))
    this.spot.setColors(t.scene.overhangRed, t.scene.overhangAmber)
    // The contact box's stripes take the clearance zones' red: 3:1 on the light bed too (ui spec 5). Its edge and the
    // struck part's outline are two-tone, the same in both themes.
    const hitRed = lightStudio(t.scene.bgTop) ? CLEARANCE_RED_LIGHT : t.scene.overhangRed
    this.contact.setColor(hitRed)
    this.toolpaths.setGantryColor(t.scene.overhangRed)
    if (this.lookSet) this.applyLook(this.lookSet)
    this.applyMaterials()
  }

  /**
   * Sets how the studio and models are lit and graded (look.ts); null goes back to the shipped look. A look changes
   * no theme colors it leaves null, and the theme can change under it. Throws if `lookProblems` reports anything.
   */
  setLook(look: ViewportLook | null): void {
    if (look) {
      const problems = lookProblems(look)
      if (problems.length) throw new Error(`Invalid viewport look: ${problems.join('; ')}`)
    }
    this.lookSet = look ? structuredClone(look) : null
    this.applyLook(this.lookSet ?? BASELINE_LOOK)
    // cached filament materials were made with the old values
    this.mats.dispose()
    this.applyMaterials()
    this.invalidate()
  }

  /** The look the viewport draws with: the one set with setLook, or BASELINE_LOOK. */
  look(): ViewportLook {
    return structuredClone(this.lookSet ?? BASELINE_LOOK)
  }

  private applyLook(L: ViewportLook): void {
    const scene = this.theme.scene
    this.pipeline.setBackdrop(L.backdrop.top, L.backdrop.bottom, L.backdrop.center, scene)
    this.pipeline.setGrade({ ...L.backdrop, silhouette: L.geometry.silhouette, silhouetteWidthPx: L.geometry.silhouetteWidthPx })
    this.pipeline.exposure = L.lighting.exposure
    this.pipeline.aoRadius = L.geometry.aoRadiusMm
    this.pipeline.aoStrength = L.geometry.aoStrength
    this.stage.setLights(L.lighting)
    this.stage.setPlateLook(L.plate)
    setMaterialLook(this.lookSet, scene.bgTop, this.stage.scene.environment)
    if (!this.stage.envReady) this.lookBeforeEnv = true
    this.pipeline.setSilhouetteColor(cadLook(scene.bgTop).edge)
    this.shadowDirty = true
  }

  setControls(controls: ControlsPresetId | ControlsMap): void {
    const prev = this.controlsMap.id
    this.controlsMap = typeof controls === 'string' ? CONTROL_PRESETS[controls] : controls
    this.applyControls()
    // A new look brings its own tool defaults (radius, band, angles); edits to one look's bindings keep the settings.
    if (this.controlsMap.id !== prev) this.painter?.applyPreset()
    this.painter?.update({})
  }

  getControls(): ControlsMap {
    return this.controlsMap
  }

  private applyControls(): void {
    const m = this.controlsMap
    const c = this.controls
    c.rotateSpeed = m.rotateSpeed
    c.zoomSpeed = m.wheel.invert ? -m.zoomSpeed : m.zoomSpeed
    c.zoomToCursor = m.wheel.zoomToCursor
  }

  /**
   * Points OrbitControls at what the preset says the pressed button does. Runs
   * before OrbitControls sees the event. Returns the resolved action.
   */
  private routeDrag(e: PointerEvent, hit: () => Vector3 | null): DragAction {
    if (e.pointerType === 'touch') return 'rotate'
    const name = buttonName(e.button)
    if (!name) return 'none'
    const mods = modifiersOf(e, this.spaceDown)
    const action = resolveDrag(this.controlsMap, name, mods, this.mode)
    const code = orbitCodeFor(action, mods) as 0 | 1 | 2
    const key = name === 'left' ? 'LEFT' : name === 'middle' ? 'MIDDLE' : 'RIGHT'
    this.controls.mouseButtons[key] = code
    if (action === 'rotate') {
      const pivot = this.controlsMap.freeCamera ? hit() : this.orbitPivot()
      if (pivot) this.rig.retargetToDepthOf(pivot)
    }
    return action
  }

  /** What an orbit turns around: the selection's center when the look's controls orbit it, else null (keep the center). */
  private orbitPivot(): Vector3 | null {
    return this.controlsMap.orbitAround === 'selection' ? this.selectionCenter() : null
  }

  private selectionCenter(): Vector3 | null {
    const sel = [...this.objects.values()].filter((o) => this.selection.includes(o.id))
    if (!sel.length) return null
    const box = new Box3()
    for (const o of sel) {
      o.group.updateMatrixWorld(true)
      box.expandByObject(o.group)
    }
    return box.getCenter(new Vector3())
  }

  /** Trackpad two-finger scrolls become pan or rotate when the preset says so; pinch and mouse wheels stay with OrbitControls. */
  private routeWheel(e: WheelEvent): void {
    // In the paint tool the wheel with the look's parameter key changes radius, band, fill angle or gap area, and with its clip key
    // moves the clipping plane (Orca: Ctrl and Alt; PrusaSlicer: Alt and Ctrl). A pinch also arrives with ctrlKey, in small
    // fractional steps, so only whole notches count. Alt wins over Ctrl, since Windows reports Right Alt as both.
    if (this.tool === 'paint' && e.deltaMode === 0 ? Number.isInteger(e.deltaY) && Math.abs(e.deltaY) >= 40 : this.tool === 'paint') {
      const pb = this.controlsMap.gizmo.paint
      const key = e.altKey ? 'alt' : e.ctrlKey || e.metaKey ? 'ctrl' : e.shiftKey ? 'shift' : null
      if (key && (key === pb.wheelParamKey || key === pb.wheelClipKey)) {
        e.preventDefault()
        e.stopImmediatePropagation()
        const target = this.selection[0] ? this.objects.get(this.selection[0]) : [...this.objects.values()][0]
        this.painter.wheel(e.deltaY > 0 ? -1 : 1, key === pb.wheelParamKey ? 'param' : 'clip', this.camera, target ?? null)
        return
      }
    }
    const action = resolveWheel(this.controlsMap, e)
    if (action === 'zoom') return
    e.preventDefault()
    e.stopImmediatePropagation()
    const h = this.canvas.clientHeight
    if (action === 'pan') this.rig.panBy(-e.deltaX, -e.deltaY, h)
    else this.rig.orbitBy(-e.deltaX, -e.deltaY, h, this.controlsMap.rotateSpeed)
    this.cameraMoved = true
    this.invalidate()
  }

  getCamera(): CameraState {
    const t = this.controls.target
    const off = this.camera.position.clone().sub(t)
    const d = off.length()
    return {
      target: this.worldToBed(t),
      azimuthDeg: Math.atan2(off.x, off.z) / DEG,
      elevationDeg: Math.asin(Math.max(-1, Math.min(1, off.y / Math.max(1e-6, d)))) / DEG,
      distanceMm: d,
    }
  }

  setCamera(state: Partial<CameraState>, opts: { animate?: boolean } = {}): void {
    const cur = this.getCamera()
    const s = { ...cur, ...state }
    const target = new Vector3(...s.target).applyMatrix4(this.stage.bedMatrix())
    const az = s.azimuthDeg * DEG
    const el = Math.max(-89, Math.min(89, s.elevationDeg)) * DEG
    const pos = target.clone().add(new Vector3(Math.sin(az) * Math.cos(el), Math.sin(el), Math.cos(az) * Math.cos(el)).multiplyScalar(s.distanceMm))
    this.rig.preset = null
    this.rig.go({ pos, target }, opts.animate ?? false, performance.now())
    this.invalidate()
  }

  // ---------- plate tools ----------

  private bindPointer(): void {
    const el = this.canvas
    const ray = new Raycaster()
    const ndc = new Vector2()
    const plane = new Plane(new Vector3(0, 1, 0), 0)
    const hit = new Vector3()
    let down: { x: number; y: number } | null = null
    // A touch held still this long asks for the menu, as a right click does; it is cleared by a move or a second finger.
    // With Select Other on (`holdPick`), a touch or a left press held still asks for its list instead (`holdpick`).
    // `held` is set once the hold time is up: the press then counts as held on the next frame or at its lift.
    let press: { x: number; y: number; slop: number; t0: number; timer: ReturnType<typeof setTimeout>; held?: () => void } | null = null
    const stopPress = (): void => {
      if (press) clearTimeout(press.timer)
      press = null
    }
    // A finger's move on a model that a second finger joins: the first finger is handed to the camera (true while it is).
    let handing = false
    /**
     * A second finger while a first one moves a model: the move was the start of a pinch. The model goes back, and the
     * first finger goes to the camera as if it had just pressed, so both fingers zoom and turn the view.
     */
    const pinchFromMove = (d: Drag): void => {
      this.cancelDrag()
      stopPress()
      down = null
      handing = true
      try {
        el.dispatchEvent(new PointerEvent('pointerdown', { pointerId: d.pointerId, pointerType: 'touch', isPrimary: true, clientX: d.at[0], clientY: d.at[1], button: 0, buttons: 1, bubbles: true }))
      } finally {
        handing = false
      }
    }
    const setRay = (e: { clientX: number; clientY: number }): void => {
      const r = el.getBoundingClientRect()
      ndc.set(((e.clientX - r.left) / r.width) * 2 - 1, (-(e.clientY - r.top) / r.height) * 2 + 1)
      ray.setFromCamera(ndc, this.camera)
    }
    /** What the ray through a client point hits on the models, nearest first: the nearest alone unless `all`. */
    const rayHits = (e: { clientX: number; clientY: number }, all: boolean): Intersection[] => {
      if (this.mode !== 'prepare') return []
      setRay(e)
      const meshes: Mesh[] = []
      for (const o of this.objects.values()) for (const p of o.parts) meshes.push(p.mesh)
      const clipped = this.painter.clipPlane() !== null
      // With the painter's clipping plane on, what lies in front of it cannot be hit, and the cut opens the model so the
      // inside of its far wall can be reached: back faces count for the ray while the plane is on, as in Orca.
      const sides = clipped ? meshes.map((m) => (m.material as Material).side) : []
      if (clipped) for (const m of meshes) (m.material as Material).side = DoubleSide
      const hits = ray.intersectObjects(meshes, false)
      if (clipped) meshes.forEach((m, i) => ((m.material as Material).side = sides[i] ?? FrontSide))
      const kept = clipped ? hits.filter((x) => !this.painter.isClipped(x.point)) : hits
      return all ? kept : kept.slice(0, 1)
    }
    const toHit = (h: Intersection): PickHit | null => {
      const entry = this.objects.get(h.object.userData.objectId as string)
      // a part drawn spread apart reports the point where it prints: its own frame, through the object's
      const point = h.object.position.lengthSq() > 0 ? entry?.group.localToWorld(h.object.worldToLocal(h.point.clone())) ?? h.point : h.point
      return entry ? { entry, part: (h.object.userData.partIndex as number) ?? 0, point, drawn: h.point, face: h.faceIndex ?? -1, dir: ray.ray.direction.clone(), depth: h.distance } : null
    }
    const pick = (e: { clientX: number; clientY: number }): PickHit | null => {
      const h = rayHits(e, false)[0]
      return h ? toHit(h) : null
    }
    this.pickFn = pick
    /** A miss by a few pixels: the first hit on rings around the click, out to NEAR_PICK_PX, nearest ring first. */
    const pickNear = (e: { clientX: number; clientY: number }): PickHit | null => {
      for (let r = NEAR_PICK_PX / 3; r <= NEAR_PICK_PX + 1e-6; r += NEAR_PICK_PX / 3) {
        for (let k = 0; k < 8; k++) {
          const h = pick({ clientX: e.clientX + r * Math.cos((k * Math.PI) / 4), clientY: e.clientY + r * Math.sin((k * Math.PI) / 4) })
          if (h && h.face >= 0) return h
        }
      }
      return null
    }
    this.pickAllFn = (e) => rayHits(e, true).map(toHit).filter((h): h is PickHit => h !== null)
    /** The menu event for a point: what is under it, as a pick reports it. */
    const contextAt = (e: { clientX: number; clientY: number }): ViewportEvents['contextpick'] => {
      const p = pick(e)
      return { objectId: p?.entry.id ?? null, partIndex: p?.part ?? null, triangle: p && p.face >= 0 ? p.face : null, point: p ? this.worldToBed(p.point) : null, screen: [e.clientX, e.clientY] }
    }
    const bedHit = (e: PointerEvent): [number, number] | null => {
      setRay(e)
      if (!ray.ray.intersectPlane(plane, hit)) return null
      const b = this.worldToBed(hit)
      return [b[0], b[1]]
    }
    /** The ear under the cursor: by the model's hit point when the cursor is over the model, else by the bed under it. */
    const earAt = (e: PointerEvent, p: PickHit | null): { objectId: string; index: number } | null => {
      let xy: [number, number] | null = null
      if (p) {
        const b = this.worldToBed(p.point)
        xy = [b[0], b[1]]
      } else xy = bedHit(e)
      return xy ? this.brim.hit(xy[0], xy[1]) : null
    }
    /** Bed point under the cursor for a dragged ear: the model's hit, else the bed plane. */
    const earPoint = (e: PointerEvent): [number, number, number] | null => {
      const h = pick(e)
      if (h) return this.worldToBed(h.point)
      const bh = bedHit(e)
      return bh ? [bh[0], bh[1], 0] : null
    }
    // Sketch hovers and point drags go out at most once per frame, with the latest cursor.
    type SketchPending = { kind: 'hover' | 'drag'; e: { clientX: number; clientY: number; shiftKey: boolean; altKey: boolean; ctrlKey: boolean; metaKey: boolean }; handle?: number }
    let sketchPending: SketchPending | null = null
    const flushSketch = (): void => {
      const p = sketchPending
      sketchPending = null
      if (p && (p.kind === 'hover' ? this.sketchOn() : this.sketchDrag)) this.sketchEvent(p.kind, p.e, p.handle)
    }
    const queueSketch = (kind: SketchPending['kind'], e: PointerEvent, handle?: number): void => {
      const first = sketchPending === null
      sketchPending = { kind, e: { clientX: e.clientX, clientY: e.clientY, shiftKey: e.shiftKey, altKey: e.altKey, ctrlKey: e.ctrlKey, metaKey: e.metaKey }, ...(handle !== undefined ? { handle } : {}) }
      if (first) requestAnimationFrame(flushSketch)
    }
    // Probe hovers go out at most once per frame, with the latest cursor, and only while a tool asks.
    let probePending: { clientX: number; clientY: number } | null = null
    let probeLast = ''
    const flushProbe = (): void => {
      const p = probePending
      probePending = null
      if (!p || !this.probeHover || this.tool !== 'probe') return
      const h = pick(p)
      const ev = h && h.face >= 0 ? { objectId: h.entry.id, partIndex: h.part, triangle: h.face, point: this.worldToBed(h.point) } : null
      const key = ev ? `${ev.objectId}:${ev.partIndex}:${ev.point.map((v) => v.toFixed(3)).join(',')}` : ''
      if (key === probeLast) return
      probeLast = key
      this.emit('probehover', ev)
    }
    // The toolpath look's hover picks at most once per frame too: a pick tests every triangle of the models under the
    // ray, and pointer moves come faster than frames.
    let solidPending: { clientX: number; clientY: number } | null = null
    const flushSolid = (): void => {
      const p = solidPending
      solidPending = null
      if (!p || !this.toolpathLook.on || this.mode !== 'prepare' || this.drag) return
      this.hoverSolid(pick(p)?.entry.id ?? null)
    }
    const queueSolid = (e: PointerEvent): void => {
      const first = solidPending === null
      solidPending = { clientX: e.clientX, clientY: e.clientY }
      if (first) requestAnimationFrame(flushSolid)
    }
    // Finished sketch hovers while a tool picks them, at most once per frame.
    let finishedPending: { clientX: number; clientY: number } | null = null
    const queueSketchHover = (e: PointerEvent): void => {
      const first = finishedPending === null
      finishedPending = { clientX: e.clientX, clientY: e.clientY }
      if (first)
        requestAnimationFrame(() => {
          const p = finishedPending
          finishedPending = null
          if (p && this.sketchPicking && this.tool === 'probe') this.hoverFinished(p)
        })
    }
    const queueProbe = (e: PointerEvent): void => {
      const first = probePending === null
      probePending = { clientX: e.clientX, clientY: e.clientY }
      if (first) requestAnimationFrame(flushProbe)
    }
    // The pointer whose press was taken last. What that press started is its own: another finger or a palm that comes
    // down, moves or lifts meanwhile does nothing but end a hold.
    let holder: number | null = null
    const stray = (e: PointerEvent): boolean =>
      e.pointerId !== holder && !!(this.painting || this.drag || this.scaleDrag || this.rotDrag || this.arrowDrag || this.cutDrag || this.pushDrag || this.sketchDrag || this.brimDrag || this.boxDrag)
    const onDown = (e: PointerEvent): void => {
      if (handing) return
      const d0 = this.drag
      if (d0 && d0.pointerType === 'touch' && e.pointerType === 'touch' && e.pointerId !== d0.pointerId) return pinchFromMove(d0)
      if (stray(e)) return stopPress()
      holder = e.pointerId
      const p0 = pick(e)
      const action = this.routeDrag(e, () => p0?.drawn ?? null)
      down = { x: e.clientX, y: e.clientY }
      if (this.mode !== 'prepare') return
      stopPress()
      const touch = e.pointerType === 'touch'
      // a left press on a model with no keys held, in Model's plain selection
      const held = !touch && this.holdPick && p0 !== null && e.button === 0 && !e.shiftKey && !e.altKey && !e.ctrlKey && !e.metaKey && (this.tool === 'select' || this.tool === 'move') && !this.cut && !this.sketchOn()
      if ((touch && e.isPrimary && this.tool !== 'paint' && this.tool !== 'brim' && !this.sketchOn()) || held) {
        const at = { clientX: e.clientX, clientY: e.clientY }
        // what is under the press now: a press that selects may frame the view before the hold ends
        const under = this.holdPick ? this.pickAllFn(at) : []
        press = {
          x: e.clientX,
          y: e.clientY,
          slop: touch ? LONG_PRESS_SLOP_PX : HOLD_SLOP_PX,
          t0: performance.now(),
          timer: setTimeout(() => {
            // The browser hands a moving finger or pointer to the page once a frame, so a late frame can still hold a
            // move made before now: the press counts as held on the next frame, or at the lift if that comes first
            // (it comes after those moves), unless a move has ended it by then. After a long frame the moves can wait
            // past the next frame too, so while frames come late the hold waits a frame more, a few frames at most.
            const p = press
            if (!p) return
            // a timer that runs late ran after a long task, which is just when moves are still waiting
            let last = performance.now()
            let late = last - p.t0 > LONG_PRESS_MS + LATE_FRAME_MS
            let waits = HOLD_LATE_FRAMES
            const settle = (now: number): void => {
              if (press !== p) return
              late ||= now - last > LATE_FRAME_MS
              last = now
              if (late && waits-- > 0) {
                late = false
                requestAnimationFrame(settle)
              } else p.held?.()
            }
            p.held = () => {
              if (press !== p) return
              press = null
              // the lift is not a tap or a click now
              down = null
              // a move the press started goes back, so a finger that drifts under the menu or list moves nothing
              this.dropStillDrag()
              if (!this.holdPick) return void this.emit('contextpick', contextAt(at))
              this.emit('holdpick', { screen: [at.clientX, at.clientY], touch, hits: this.patchesOf(under) })
            }
            requestAnimationFrame(settle)
          }, LONG_PRESS_MS),
        }
      } else if (touch) stopPress()
      if (this.tool === 'brim') {
        if (e.button === 2) {
          // A right click on an ear removes it; anywhere else the button keeps its camera job.
          const ear = earAt(e, p0)
          if (ear) {
            this.emit('brimremove', ear)
            e.stopPropagation()
            e.preventDefault()
          }
          return
        }
        if (e.button !== 0) return
        const ear = earAt(e, p0)
        if (e.shiftKey || e.altKey) {
          // Shift draws a selection rectangle, Alt a deselect rectangle; a click without a drag toggles the ear under it.
          this.brimDrag = { kind: 'rect', x0: e.clientX, y0: e.clientY, mode: e.altKey ? 'remove' : 'add', ear, moved: false }
        } else if (ear) {
          this.brimDrag = { kind: 'ear', objectId: ear.objectId, index: ear.index, moved: false }
        } else return
        this.controls.enabled = false
        el.setPointerCapture(e.pointerId)
        e.stopPropagation()
        return
      }
      // Model's box select: Shift and a left drag from empty space, with no tool open. On a model the press moves it.
      if (this.boxSelect && e.button === 0 && e.shiftKey && !p0 && (this.tool === 'select' || this.tool === 'move') && !this.cut && !this.sketchOn()) {
        this.boxDrag = { x0: e.clientX, y0: e.clientY, moved: false }
        this.controls.enabled = false
        el.setPointerCapture(e.pointerId)
        e.stopPropagation()
        return
      }
      if (e.button !== 0 && !(e.button === 2 && this.tool === 'paint')) return
      if (this.cut) {
        setRay(e)
        if (this.cutDown(ray, e)) {
          el.setPointerCapture(e.pointerId)
          e.stopPropagation()
        }
        // While a cut is set up the model stays put: a press off the gizmo is the camera's.
        return
      }
      if (this.sketchOn()) {
        // A press on a sketch point drags it, as does one on a drawing tool's drag point (handle -1); anywhere else the
        // press is the camera's, and a click is the tool's.
        const s = this.sketchLayer.scene!
        const at = this.sketchAt(e)
        const tol = at ? 8 * this.mmPerPx(fromPlane(s.frame, at)) : 0
        const h = at ? this.sketchLayer.handleAt(at, tol) : -1
        if (h >= 0 || (at && this.sketchLayer.dragFromAt(at, tol))) {
          this.sketchDrag = { handle: h }
          this.controls.enabled = false
          el.setPointerCapture(e.pointerId)
          e.stopPropagation()
        }
        return
      }
      if (this.push && this.tool === 'probe') {
        if (this.pushDown(e, p0)) {
          el.setPointerCapture(e.pointerId)
          e.stopPropagation()
        }
        return
      }
      if (this.tool === 'move') {
        setRay(e)
        if (this.arrowDown(ray, e)) {
          // a finger held on a handle drags it; it is not a press for the menu
          stopPress()
          el.setPointerCapture(e.pointerId)
          e.stopPropagation()
          return
        }
      }
      if (this.tool === 'rotate') {
        setRay(e)
        if (this.rotDown(ray, e)) {
          // a finger held on a handle drags it; it is not a press for the menu
          stopPress()
          el.setPointerCapture(e.pointerId)
          e.stopPropagation()
          return
        }
      }
      if (this.tool === 'scale') {
        this.keys = { shift: e.shiftKey, ctrl: e.ctrlKey || e.metaKey, alt: e.altKey }
        setRay(e)
        if (this.scaleDown(ray)) {
          // a finger held on a handle drags it; it is not a press for the menu
          stopPress()
          el.setPointerCapture(e.pointerId)
          e.stopPropagation()
        }
        return
      }
      const p = p0
      if (!p) return
      if (this.tool === 'face' || this.tool === 'probe') return
      if (this.tool === 'paint') {
        if (this.paintDown(e, p)) e.stopPropagation()
        return
      }
      // A plate that is only viewed: the press selects on release, as a click does, and a drag turns the view. With the
      // select tool the preset decides whether the press moves the model or orbits the view; on a phone only a finger on
      // a model already selected moves it.
      const on = { selected: this.selection.includes(p.entry.id) }
      if (!pressMovesModel({ on, tool: this.tool, mods: modifiersOf(e, this.spaceDown), action, primary: e.isPrimary }, this.controlsMap, this.movable)) return
      // with Ctrl (Cmd) the press is a click that adds or takes out an object, not a drag
      if (e.ctrlKey || e.metaKey) return
      // a press on one object of a multi-selection drags all of it; anywhere else it picks that one object
      const sel = this.selectedEntries()
      const together = sel.length > 1 && sel.some((o) => o.id === p.entry.id)
      if (!together) this.selectIds([p.entry.id])
      // the spread stays until the press turns into a drag (onMove, past CLICK_SLOP_PX): a click picks what it was on
      this.settleNow?.()
      const bh = bedHit(e)
      if (!bh) return
      const m = p.entry.group.matrix.toArray()
      // the box that has to stay on the bed: the object's, or the whole selection's
      const box = together ? this.groupBedBox(sel) : this.bedBox(p.entry)
      const tx = m[12] ?? 0
      const ty = m[13] ?? 0
      this.drag = {
        entry: p.entry,
        group: together ? this.startsOf(sel) : null,
        kind: this.tool === 'rotate' ? 'rotate' : 'move',
        start: m,
        offset: [tx - bh[0], ty - bh[1]],
        rel: { min: [box.min.x - tx, box.min.y - ty], max: [box.max.x - tx, box.max.y - ty] },
        startX: e.clientX,
        center: [(box.min.x + box.max.x) / 2, (box.min.y + box.max.y) / 2],
        startYaw: Math.atan2(m[1] ?? 0, m[0] ?? 1),
        press: [e.clientX, e.clientY],
        pointerType: e.pointerType,
        pointerId: e.pointerId,
        at: [e.clientX, e.clientY],
        // on a phone a finger moves the model only once it is past the tap slop; anything else moves it at once
        live: !moveWaitsForSlop(e.pointerType, this.movable),
        hit: p,
      }
      this.controls.enabled = false
      el.setPointerCapture(e.pointerId)
      e.stopPropagation()
    }
    // The pointer's last spot over the view with no button down, so face hover can be asked again where it rests.
    let resting: { clientX: number; clientY: number } | null = null
    this.rehoverFace = () => {
      if (resting && !this.drag && this.mode === 'prepare') this.hoverFace(pick(resting))
    }
    const onMove = (e: PointerEvent): void => {
      if (stray(e)) return
      resting = e.buttons === 0 ? { clientX: e.clientX, clientY: e.clientY } : null
      if (press && Math.hypot(e.clientX - press.x, e.clientY - press.y) > press.slop) stopPress()
      if (this.boxDrag) {
        const bx = this.boxDrag
        if (Math.hypot(e.clientX - bx.x0, e.clientY - bx.y0) >= 4) bx.moved = true
        if (bx.moved) this.showBoxRect(bx.x0, bx.y0, e.clientX, e.clientY)
        return
      }
      if (this.brimDrag) {
        const bd = this.brimDrag
        const dist = down ? Math.hypot(e.clientX - down.x, e.clientY - down.y) : 0
        if (dist >= 4) bd.moved = true
        if (bd.kind === 'ear' && bd.moved) {
          const pt = earPoint(e)
          if (pt) this.emit('brimmove', { objectId: bd.objectId, index: bd.index, point: pt, final: false })
        } else if (bd.kind === 'rect' && bd.moved) this.showBrimRect(bd.x0, bd.y0, e.clientX, e.clientY, bd.mode)
        return
      }
      if (this.scaleDrag) {
        setRay(e)
        this.scaleMove(ray, e)
        return
      }
      if (this.rotDrag) {
        setRay(e)
        this.rotMove(ray, e)
        return
      }
      if (this.arrowDrag) {
        setRay(e)
        this.arrowMove(ray, e)
        return
      }
      if (this.cutDrag) {
        setRay(e)
        this.cutMove(ray, e)
        return
      }
      if (this.pushDrag) {
        this.pushMove(e)
        return
      }
      if (this.sketchDrag) {
        queueSketch('drag', e, this.sketchDrag.handle)
        return
      }
      if (e.buttons === 0 && this.mode === 'prepare' && !this.drag) {
        if (this.sketchOn()) queueSketch('hover', e)
        if (this.originPlanes.shown) {
          setRay(e)
          if (this.originPlanes.hover(this.originPlanes.at(ray)?.plane ?? null)) this.invalidate()
        }
        if (this.cut) {
          setRay(e)
          this.cutHover(ray)
        } else if (this.tool === 'rotate') {
          setRay(e)
          this.ringHover(ray)
        } else if (this.tool === 'move' && this.moveHandles) {
          setRay(e)
          this.arrowHover(ray)
        }
      }
      if (this.tool === 'scale' && e.buttons === 0) {
        this.keys = { shift: e.shiftKey, ctrl: e.ctrlKey || e.metaKey, alt: e.altKey }
        setRay(e)
        this.updateGizmo()
        if (this.gizmo.setHover(this.gizmo.hit(ray))) {
          this.canvas.style.cursor = this.gizmo.hit(ray) ? 'pointer' : ''
          this.updateGizmo()
          this.invalidate()
        }
      }
      const d = this.drag
      if (!d) {
        if (this.toolpathLook.on && this.mode === 'prepare' && e.buttons === 0) queueSolid(e)
        if ((this.tool === 'face' || (this.tool === 'probe' && this.probeFaces) || (this.pickFaces && this.tool !== 'probe')) && this.mode === 'prepare' && e.buttons === 0) this.hoverFace(pick(e))
        // edges light and win where they print, so hovering them waits while the parts are drawn spread
        if (this.pickEdges && !this.explode && this.tool !== 'probe' && this.mode === 'prepare' && e.buttons === 0) {
          const h = pick(e)
          const key = h && h.face >= 0 ? `${h.entry.id}:${h.part}:${h.face}:${Math.round(h.point.x * 4)}:${Math.round(h.point.y * 4)}:${Math.round(h.point.z * 4)}` : ''
          if (key !== this.edgeHoverAt) {
            this.edgeHoverAt = key
            this.emit('edgehover', h && h.face >= 0 ? { objectId: h.entry.id, partIndex: h.part, triangle: h.face, point: this.worldToBed(h.point), screen: [e.clientX, e.clientY] } : null)
          }
        }
        if (this.tool === 'probe' && this.probeHover && this.mode === 'prepare' && e.buttons === 0) queueProbe(e)
        if (this.tool === 'probe' && this.sketchPicking && this.mode === 'prepare' && e.buttons === 0) queueSketchHover(e)
        if (this.tool === 'paint' && this.mode === 'prepare') this.paintMove(e, pick)
        if (this.tool === 'brim' && this.mode === 'prepare' && e.buttons === 0) {
          const h = pick(e)
          const bp = h ? this.worldToBed(h.point) : null
          if (this.brim.setHover(bp ? [bp[0], bp[1]] : null)) this.invalidate()
        }
        return
      }
      if (e.pointerId !== d.pointerId) return
      d.at = [e.clientX, e.clientY]
      if (!d.live) {
        if (!touchMoveStarted(d.press, d.at)) return
        d.live = true
      }
      // past the click slop the press is a drag of the model: it moves the parts where they print
      if (this.explode && Math.hypot(e.clientX - d.press[0], e.clientY - d.press[1]) >= CLICK_SLOP_PX) this.dropExplode('drag')
      const bed = this.stage.bed
      const m = new Matrix4().fromArray(d.start)
      if (d.kind === 'move') {
        const bh = bedHit(e)
        if (!bh) return
        let x = bh[0] + d.offset[0]
        let y = bh[1] + d.offset[1]
        const mv = this.controlsMap.gizmo.move
        if (this.modDown(mv.snapKey, { shift: e.shiftKey, ctrl: e.ctrlKey || e.metaKey, alt: e.altKey })) {
          // Orca and Bambu Studio round a move to a step while Shift is down; the model's own offset is kept.
          x = Math.round(x / mv.snapStepMm) * mv.snapStepMm
          y = Math.round(y / mv.snapStepMm) * mv.snapStepMm
        }
        const edge = this.moveEdge(d, e)
        if (edge && this.edgeHook) {
          // The app's edge hook lets the footprint go past the bed's edges, as far as it says.
          const reach = this.edgeHook.reachMm()
          x = Math.max(-d.rel.max[0] - reach, Math.min(bed.widthMm - d.rel.min[0] + reach, x))
          y = Math.max(-d.rel.max[1] - reach, Math.min(bed.depthMm - d.rel.min[1] + reach, y))
          edge.box = { min: [x + d.rel.min[0], y + d.rel.min[1]], max: [x + d.rel.max[0], y + d.rel.max[1]] }
          edge.client = [e.clientX, e.clientY]
        } else {
          x = Math.max(-d.rel.min[0], Math.min(bed.widthMm - d.rel.max[0], x))
          y = Math.max(-d.rel.min[1], Math.min(bed.depthMm - d.rel.max[1], y))
        }
        m.elements[12] = x
        m.elements[13] = y
      } else {
        let yaw = d.startYaw + (e.clientX - d.startX) * 0.012
        const rb = this.controlsMap.gizmo.rotate
        if (this.modDown(rb.snapKey, { shift: e.shiftKey, ctrl: e.ctrlKey || e.metaKey, alt: e.altKey })) yaw = snapAngle(yaw, rb.snapStepDeg)
        const [cx, cy] = d.center
        const r = new Matrix4().makeTranslation(cx, cy, 0).multiply(new Matrix4().makeRotationZ(yaw - d.startYaw)).multiply(new Matrix4().makeTranslation(-cx, -cy, 0))
        m.premultiply(r)
      }
      if (d.edge && this.edgeHook) this.edgeHook.move(this.edgeInfo(d.edge))
      if (d.group) {
        // the pressed object's change, start to now, applied to every object of the selection
        const change = m.clone().multiply(new Matrix4().fromArray(d.start).invert())
        this.placeGroup(applyToAll(d.group, change.toArray()), false)
        return this.invalidate()
      }
      d.entry.group.matrix.copy(m)
      d.entry.group.matrixWorldNeedsUpdate = true
      this.emit('transform', { id: d.entry.id, transform: m.toArray(), final: false })
      this.invalidate()
    }
    const onUp = (e: PointerEvent): void => {
      if (stray(e)) return
      press?.held?.()
      stopPress()
      if (this.boxDrag) {
        const bx = this.boxDrag
        this.boxDrag = null
        this.controls.enabled = true
        if (this.boxRectEl) this.boxRectEl.style.display = 'none'
        down = null
        if (bx.moved) this.emit('boxselect', { ids: this.boxObjects(bx.x0, bx.y0, e.clientX, e.clientY), dir: boxDir(bx.x0, e.clientX) })
        return
      }
      if (this.brimDrag) {
        const bd = this.brimDrag
        this.brimDrag = null
        this.controls.enabled = true
        this.hideBrimRect()
        down = null
        if (bd.kind === 'ear') {
          if (bd.moved) {
            const pt = earPoint(e)
            if (pt) this.emit('brimmove', { objectId: bd.objectId, index: bd.index, point: pt, final: true })
          } else this.emit('brimselect', { objectId: bd.objectId, indices: [bd.index], mode: 'set' })
        } else if (!bd.moved) {
          if (bd.ear) {
            const mode = bd.mode === 'remove' ? 'remove' : this.brim.isSelected(bd.ear.objectId, bd.ear.index) ? 'remove' : 'add'
            this.emit('brimselect', { objectId: bd.ear.objectId, indices: [bd.ear.index], mode })
          }
        } else this.brimRectSelect(bd.x0, bd.y0, e.clientX, e.clientY, bd.mode)
        return
      }
      if (this.scaleDrag) {
        this.scaleEnd(false)
        down = null
        return
      }
      if (this.rotDrag) {
        this.rotEnd(false)
        down = null
        return
      }
      if (this.arrowDrag) {
        this.arrowEnd(false)
        down = null
        return
      }
      if (this.cutDrag) {
        this.cutEnd(false)
        down = null
        return
      }
      if (this.sketchDrag) {
        if (sketchPending?.kind === 'drag') flushSketch()
        const h = this.sketchDrag.handle
        this.sketchDrag = null
        this.controls.enabled = true
        this.sketchEvent('release', e, h)
        down = null
        return
      }
      // A press that never became a push drag is a click.
      if (this.pushDrag && this.pushEnd(false)) {
        down = null
        return
      }
      if (this.painting) {
        this.painting = null
        this.controls.enabled = true
        this.painter.end()
        down = null
        return
      }
      const d = this.drag
      // a press on a model that ends as a click picks what the press was on
      let pressed: PickHit | null = null
      if (d) {
        this.drag = null
        this.controls.enabled = true
        // Model with faces or edges in the pick filter: a press that never moved is a click, and picks what is under it.
        // A finger that never went past the tap slop is a tap the same way.
        const click = !d.live || ((this.pickFaces || this.pickEdges) && e.button === 0 && down !== null && Math.hypot(e.clientX - down.x, e.clientY - down.y) < CLICK_SLOP_PX)
        if (click) {
          pressed = d.hit
          if (d.edge) this.edgeHook?.cancel()
          // put back any sub-click nudge the drag made
          if (d.group) this.endGroup(d.group, true)
          else {
            d.entry.group.matrix.fromArray(d.start)
            d.entry.group.matrixWorldNeedsUpdate = true
          }
        } else {
          if (d.edge && this.edgeRelease(d.edge)) {
            this.objectsMoved()
            down = null
            return
          }
          if (d.group) this.endGroup(d.group, false)
          else this.emit('transform', { id: d.entry.id, transform: d.entry.group.matrix.toArray(), final: true })
          this.objectsMoved()
          down = null
          return
        }
      }
      if (!down) return
      const moved = Math.hypot(e.clientX - down.x, e.clientY - down.y)
      down = null
      if (moved < 5 && this.sketchOn() && (e.button === 0 || e.button === 2)) {
        // Sketch clicks belong to the sketch: nothing is picked or selected.
        this.sketchEvent(e.button === 0 ? 'click' : 'context', e)
        return
      }
      // A right click that stayed put asks for a menu; paint erases with that button and brim removes ears with it.
      if (moved < 5 && e.button === 2 && this.mode === 'prepare' && this.tool !== 'paint' && this.tool !== 'brim') {
        this.emit('contextpick', contextAt(e))
        return
      }
      if (moved >= 5 || e.button !== 0) return
      const p = pressed ?? pick(e)
      // Model's edge picks and the modeling tools: a click on an outline edge, or just past it, misses the model, so the
      // nearest hit a few pixels away goes along for the edge pick (only on a miss, so a click costs no more otherwise).
      const nearHit = !p && this.mode === 'prepare' && (this.tool === 'probe' || this.pickEdges) ? pickNear(e) : null
      const near = nearHit ? { objectId: nearHit.entry.id, partIndex: nearHit.part, triangle: nearHit.face, point: this.worldToBed(nearHit.point) } : null
      // the selection as it was before the pick: a host may set its own selection while it answers the pick
      const was = [...this.selection]
      // an origin plane counts when nothing solid is in front of it
      setRay(e)
      const op = this.originPlanes.at(ray)
      // depth along the ray: the point reported is where the part prints, which a spread may have moved
      const onPlane = op && (!p || op.distance < (p.depth ?? p.point.distanceTo(ray.ray.origin))) ? op.plane : null
      // a finished sketch under the click, while a tool picks them
      const sketch = this.tool === 'probe' ? this.finishedAt(e) : null
      this.emit('pick', { objectId: p?.entry.id ?? null, partIndex: p?.part ?? null, point: p ? this.worldToBed(p.point) : null, triangle: p && p.face >= 0 ? p.face : null, bed: bedHit(e), ...(onPlane ? { originPlane: onPlane } : {}), ...(e.shiftKey ? { shift: true } : {}), ...(e.metaKey || e.ctrlKey ? { toggle: true } : {}), screen: [e.clientX, e.clientY], ...(near ? { near } : {}), ...(sketch ? { sketch } : {}) })
      if (this.pathsShown() && !p) {
        // A click on a toolpath: which path it is, so the app can show the setting that made it.
        setRay(e)
        const toBed = this.stage.bedRoot.matrixWorld.clone().invert()
        // the paths are in machine coordinates, which setPreviewOrigin shifts onto the bed
        const shift = this.stage.previewRoot.position
        const o = ray.ray.origin.clone().applyMatrix4(toBed).sub(shift)
        const d = ray.ray.direction.clone().transformDirection(toBed)
        const r = el.getBoundingClientRect()
        const hitPath = this.toolpaths.pick(o, d, (2 * Math.tan((this.camera.fov * Math.PI) / 360)) / Math.max(1, r.height))
        this.emit('pathpick', hitPath ? { ...hitPath, point: new Vector3(...hitPath.point).add(shift).toArray(), screen: [e.clientX - r.left, e.clientY - r.top] } : null)
        return
      }
      // The probe tool only reports: the selection stays as it is.
      if (this.tool === 'probe') return
      if (this.tool === 'face' && p) {
        const f = this.faceFromHit(p)
        if (f) this.emit('facepick', f.pick)
      }
      if (this.tool === 'brim' && p && this.mode === 'prepare') {
        const pt = this.worldToBed(p.point)
        // A click on or near an ear never adds one; while ears are selected a click on the model only deselects them.
        if (!this.brim.hit(pt[0], pt[1])) {
          if (this.brim.anySelected) this.emit('brimselect', { objectId: p.entry.id, indices: [], mode: 'set' })
          else this.emit('brimadd', { objectId: p.entry.id, point: pt })
        }
        return
      }
      if (this.mode !== 'prepare') return
      // Ctrl (Cmd) adds an object to the selection or takes it out, as in Bambu Studio and OrcaSlicer
      if (p && (e.ctrlKey || e.metaKey)) {
        const id = p.entry.id
        this.selectIds(was.includes(id) ? was.filter((x) => x !== id) : [...was, id])
      } else this.selectIds(p ? [p.entry.id] : [])
    }
    const onCancel = (e: PointerEvent): void => {
      if (stray(e)) return
      stopPress()
      this.boxDrag = null
      if (this.boxRectEl) this.boxRectEl.style.display = 'none'
      this.brimDrag = null
      this.hideBrimRect()
      this.scaleEnd(true)
      this.rotEnd(true)
      this.arrowEnd(true)
      this.cutEnd(true)
      this.pushEnd(true)
      if (this.sketchDrag) {
        this.sketchDrag = null
        sketchPending = null
      }
      if (this.painting) {
        this.painting = null
        this.painter.end()
      }
      if (this.drag) {
        const d = this.drag
        this.drag = null
        if (d.edge) this.edgeHook?.cancel()
        // a group's drag puts every object of it back, not only the pressed one
        if (d.group) this.endGroup(d.group, true)
        else {
          d.entry.group.matrix.fromArray(d.start)
          d.entry.group.matrixWorldNeedsUpdate = true
        }
        this.invalidate()
      }
      this.controls.enabled = true
      down = null
    }
    const onWheel = (e: WheelEvent): void => {
      if (this.tool === 'brim' && this.mode === 'prepare' && (e.ctrlKey || e.metaKey)) {
        e.preventDefault()
        e.stopPropagation()
        this.emit('brimwheel', { delta: e.deltaY < 0 ? 1 : -1 })
        return
      }
      this.routeWheel(e)
    }
    const onKey = (e: KeyboardEvent): void => {
      // Shift+F10 or the menu key: the keyboard's right click, for what is selected, at the middle of the view
      if (this.mode === 'prepare' && (e.key === 'ContextMenu' || (e.key === 'F10' && e.shiftKey))) {
        e.preventDefault()
        const r = el.getBoundingClientRect()
        this.emit('contextpick', { objectId: null, partIndex: null, triangle: null, point: null, screen: [r.left + r.width / 2, r.top + r.height / 2], key: true })
        return
      }
      if (e.key === 'Escape') this.selectIds([])
      if (e.code === 'Space') {
        this.spaceDown = true
        e.preventDefault()
      }
    }
    const onKeyUp = (e: KeyboardEvent): void => {
      if (e.code === 'Space') this.spaceDown = false
    }
    const onBlur = (): void => {
      this.spaceDown = false
    }
    const onDouble = (e: MouseEvent): void => {
      if (e.button !== 0 || this.mode !== 'prepare') return
      const dc = this.controlsMap.doubleClick
      const p = pick(e as PointerEvent)
      if (p && dc.object === 'zoom') {
        p.entry.group.updateMatrixWorld(true)
        this.frameBox(new Box3().setFromObject(p.entry.group))
      } else if (!p && dc.empty === 'fit') this.view('fit', { animate: true })
    }
    el.addEventListener('pointerdown', onDown, true)
    el.addEventListener('wheel', onWheel, { capture: true, passive: false })
    el.addEventListener('pointermove', onMove)
    el.addEventListener('pointerup', onUp)
    el.addEventListener('pointercancel', onCancel)
    const onLeave = () => {
      resting = null
      this.hoverSolid(null)
    }
    el.addEventListener('pointerleave', onLeave)
    this.cleanups.push(() => el.removeEventListener('pointerleave', onLeave))
    el.addEventListener('keydown', onKey)
    el.addEventListener('keyup', onKeyUp)
    el.addEventListener('blur', onBlur)
    el.addEventListener('dblclick', onDouble)
    this.cleanups.push(() => {
      el.removeEventListener('pointerdown', onDown, true)
      el.removeEventListener('wheel', onWheel, true)
      el.removeEventListener('pointermove', onMove)
      el.removeEventListener('pointerup', onUp)
      el.removeEventListener('pointercancel', onCancel)
      el.removeEventListener('keydown', onKey)
      el.removeEventListener('keyup', onKeyUp)
      el.removeEventListener('blur', onBlur)
      el.removeEventListener('dblclick', onDouble)
    })
  }

  private selectIds(ids: string[]): void {
    const same = ids.length === this.selection.length && ids.every((id, i) => id === this.selection[i])
    this.hostSelection.pick()
    this.selection = ids
    this.invalidate()
    if (!same) this.emit('select', { ids: [...ids] })
  }

  /** Object bounds in bed coordinates (x, y in mm; z up). */
  private bedBox(o: ObjectEntry): Box3 {
    return this.homeBox(o).applyMatrix4(this.stage.bedMatrix().invert())
  }

  dropToBed(ids?: readonly string[]): Record<string, number[]> {
    const out: Record<string, number[]> = {}
    for (const o of this.objects.values()) {
      if (ids && !ids.includes(o.id)) continue
      // precise: a turned part's loose box reaches below its lowest vertex and would leave it floating
      const z = this.homeBox(o, true).applyMatrix4(this.stage.bedMatrix().invert()).min.z
      if (!Number.isFinite(z) || Math.abs(z) < 1e-4) continue
      o.group.matrix.elements[14] = (o.group.matrix.elements[14] ?? 0) - z
      o.group.matrixWorldNeedsUpdate = true
      out[o.id] = o.group.matrix.toArray()
    }
    if (Object.keys(out).length === 0) return out
    for (const [id, m] of Object.entries(out)) this.emit('transform', { id, transform: m, final: true })
    this.objectsMoved()
    return out
  }

  arrange(opts: { animate?: boolean; gapMm?: number } = {}): Record<string, number[]> {
    const gap = opts.gapMm ?? 14
    const bed = this.stage.bed
    const usable = bed.widthMm - 20
    const items = [...this.objects.values()].map((o) => {
      const b = this.bedBox(o)
      return { o, w: b.max.x - b.min.x, d: b.max.y - b.min.y, cx: (b.min.x + b.max.x) / 2, cy: (b.min.y + b.max.y) / 2 }
    })
    items.sort((a, b) => b.d - a.d)
    const rows: { items: typeof items; w: number; d: number }[] = []
    for (const it of items) {
      let row = rows.find((r) => r.w + gap + it.w <= usable)
      if (!row) {
        row = { items: [], w: -gap, d: 0 }
        rows.push(row)
      }
      row.w += gap + it.w
      row.d = Math.max(row.d, it.d)
      row.items.push(it)
    }
    const totalD = rows.reduce((a, r) => a + r.d, 0) + gap * Math.max(0, rows.length - 1)
    if (totalD > bed.depthMm - 20) this.emit('degrade', { message: 'These models do not all fit on one plate. Scale one down or remove one.' })
    const out: Record<string, number[]> = {}
    const moves: { o: ObjectEntry; from: Matrix4; dx: number; dy: number }[] = []
    let y = bed.depthMm / 2 + totalD / 2
    for (const r of rows) {
      let x = bed.widthMm / 2 - r.w / 2
      for (const it of r.items) {
        const tx = x + it.w / 2
        const ty = y - r.d / 2
        const from = it.o.group.matrix.clone()
        const m = from.clone()
        m.elements[12] = (m.elements[12] ?? 0) + (tx - it.cx)
        m.elements[13] = (m.elements[13] ?? 0) + (ty - it.cy)
        out[it.o.id] = m.toArray()
        moves.push({ o: it.o, from, dx: tx - it.cx, dy: ty - it.cy })
        x += it.w + gap
      }
      y -= r.d + gap
    }
    const reduce = reducedMotion()
    const finish = (): void => {
      for (const mv of moves) this.emit('transform', { id: mv.o.id, transform: mv.o.group.matrix.toArray(), final: true })
      this.objectsMoved()
    }
    if (!opts.animate || reduce) {
      for (const mv of moves) {
        mv.o.group.matrix.fromArray(out[mv.o.id] ?? mv.from.toArray())
        mv.o.group.matrixWorldNeedsUpdate = true
      }
      finish()
      return out
    }
    let t0 = -1
    this.arrangeAnim = (now: number): boolean => {
      if (t0 < 0) t0 = now
      const k = Math.min(1, (now - t0) / 420)
      const e = 1 - Math.pow(1 - k, 3)
      for (const mv of moves) {
        const m = mv.from.clone()
        m.elements[12] = (m.elements[12] ?? 0) + mv.dx * e
        m.elements[13] = (m.elements[13] ?? 0) + mv.dy * e
        mv.o.group.matrix.copy(m)
        mv.o.group.matrixWorldNeedsUpdate = true
      }
      if (k >= 1) {
        this.arrangeAnim = null
        finish()
        return false
      }
      return true
    }
    this.invalidate()
    return out
  }

  // ---------- preview ----------

  setPreview(buffers: PreviewBuffers | null): void {
    if (!this.swapping && this.hold.preview(buffers)) return
    this.previewGen++
    this.previewSetAt = performance.now()
    this.firstFrameMs = null
    this.toolpaths.set(buffers)
    this.shadowDirty = true
    this.invalidate()
  }

  setHighlightSlot(slot: number | null): void {
    const next = slot !== null && slot >= 1 ? Math.floor(slot) : null
    const tools = this.toolpaths.setHighlightTool(next === null ? null : next - 1)
    if (next === this.highlightSlot) {
      if (tools) this.invalidate()
      return
    }
    this.highlightSlot = next
    this.applyMaterials()
    this.invalidate()
  }

  /** A part's color as drawn: a quarter of it while another slot is picked out. */
  private partColor(p: { color: string; slot?: number }): string {
    if (this.highlightSlot === null || p.slot === undefined || p.slot === this.highlightSlot) return p.color
    return dimHex(p.color)
  }

  setPreviewStale(stale: boolean): void {
    if (this.toolpaths.setStale(stale)) this.invalidate()
  }

  setPreviewOrigin(x: number, y: number): void {
    const root = this.stage.previewRoot
    if (root.position.x === -x && root.position.y === -y) return
    root.position.set(-x, -y, 0)
    this.shadowDirty = true
    this.invalidate()
  }

  setPreviewGhost(buffers: PreviewBuffers | null): void {
    if (!buffers) {
      if (!this.ghost) return
      this.ghost.root.removeFromParent()
      this.ghost.dispose()
      this.ghost = null
    } else {
      if (!this.ghost) {
        this.ghost = new Toolpaths(true)
        this.stage.previewRoot.add(this.ghost.root)
      }
      this.ghost.set(buffers)
      this.ghost.setRange(this.toolpaths.lo, this.toolpaths.hi, null)
    }
    this.invalidate()
  }

  /** Turns the bed outline orange (an object is off the bed). */
  setBedAlert(on: boolean): void {
    this.stage.setBedAlert(on)
    this.invalidate()
  }

  setGround(on: boolean): void {
    this.stage.setGround(on)
    this.invalidate()
  }

  /** Brightens one dual nozzle zone (by id); null resets. */
  setExcludedAreas(areas: readonly (readonly [number, number])[][]): void {
    this.stage.setExcludedAreas(areas)
    this.invalidate()
  }

  setZoneHighlight(id: string | null): void {
    this.stage.setZoneHighlight(id)
    this.invalidate()
  }

  setLayerRange(lo: number, hi: number): void {
    this.toolpaths.setRange(lo, hi, this.toolpaths.moveCut)
    this.ghost?.setRange(lo, hi, null)
    if (this.solidId !== null && this.toolpaths.narrowed()) this.hoverSolid(null)
    this.scrubbed = true
    this.shadowDirty = true
    this.invalidate()
  }

  setMoveCut(moves: number | null): void {
    this.toolpaths.setRange(this.toolpaths.lo, this.toolpaths.hi, moves)
    if (this.solidId !== null && this.toolpaths.narrowed()) this.hoverSolid(null)
    this.scrubbed = true
    this.shadowDirty = true
    this.invalidate()
  }

  setColorMode(mode: ColorMode): void {
    this.toolpaths.setColorMode(mode)
    this.invalidate()
  }

  // The app sends these again each time a printer reports its slots. A redraw of a big preview takes seconds on
  // software graphics, so only a real change draws.
  setToolColors(colors: string[]): void {
    if (this.toolpaths.setToolColors(colors)) this.invalidate()
  }

  setToolFinishes(finishes: ToolpathFinish[]): void {
    if (this.toolpaths.setToolFinishes(finishes)) this.invalidate()
  }

  setPlateStyle(style: PlateStyle): void {
    this.stage.setPlateStyle(style)
    this.shadowDirty = true
    this.invalidate()
  }

  setBedOutline(style: BedOutline): void {
    this.stage.setBedOutline(style)
    this.invalidate()
  }

  /** The printer family's toolhead, for a printer with one nozzle (`headFor` maps a profile id to it). */
  setHeadModel(model: HeadModel): void {
    this.toolpaths.setHeadModel(model)
    this.shadowDirty = true
    this.invalidate()
  }

  /** The printer's tool changer (toolhead, rack or dock to draw); null draws the printer's own single head. */
  setToolChanger(spec: ToolChangerSpec | null): void {
    this.toolpaths.setToolChanger(spec)
    this.shadowDirty = true
    this.invalidate()
  }

  /** Plays the tool change before `segment` at `seconds` into it; null returns the head to the current move. */
  setToolChange(c: { segment: number; seconds: number; fixed: number } | null): void {
    this.toolpaths.setToolChange(c)
    this.scrubbed = true
    this.shadowDirty = true
    this.invalidate()
  }

  /** Preview's "Show toolhead": false hides the moving head; the rack, dock, chute and wiper stay. */
  setShowToolhead(on: boolean): void {
    this.toolpaths.setShowToolhead(on)
    this.shadowDirty = true
    this.invalidate()
  }

  /** Preview's "Show gantry": the beam over the head and a docked head's carriage. A gantry strike shows the beam either way. */
  setShowGantry(on: boolean): void {
    this.toolpaths.setShowGantry(on)
    this.shadowDirty = true
    this.invalidate()
  }

  /**
   * Preview's "Follow the nozzle": while the head moves, the orbit target and the camera shift with it by the same
   * amount, so the view keeps its angle and zoom and the nozzle stays where it was on screen.
   */
  setFollowNozzle(on: boolean): void {
    this.toolpaths.onHead = on
      ? (x, y, z) => {
          const w = this.toolpaths.root.localToWorld(new Vector3(x, y, z))
          const d = w.sub(this.controls.target)
          if (d.lengthSq() < 1e-10) return
          this.controls.target.add(d)
          this.camera.position.add(d)
          this.invalidate()
        }
      : null
  }

  /** Each tool change's purge at the chute (from the G-code), drawn while the change plays; null for none. */
  setPurges(plans: readonly PurgePlan[] | null): void {
    this.toolpaths.setPurges(plans)
    this.invalidate()
  }

  setTravels(on: boolean): void {
    this.toolpaths.setTravels(on)
    this.invalidate()
  }

  setPreviewExtras(extras: PreviewExtras | null): void {
    this.toolpaths.setExtras(extras)
    this.invalidate()
  }

  previewExtras(): { fan: boolean; temperature: boolean } & Record<MarkerKind, boolean> {
    return { ...this.toolpaths.hasExtras(), ...this.toolpaths.hasMarkers() }
  }

  setMarkers(opts: Partial<Record<MarkerKind, boolean>>): void {
    this.toolpaths.setMarkers(opts)
    this.invalidate()
  }

  setGcodeMarkers(data: Partial<Record<'wipes' | 'toolChanges' | 'pauses', Float32Array | null>>): void {
    this.toolpaths.setGcodeMarkers(data)
    this.invalidate()
  }

  setGantry(spec: GantrySpec | null, hits: readonly GantryHit[] | null): void {
    this.toolpaths.setGantry(spec)
    this.toolpaths.setGantryHits(hits)
  }

  setStrikes(marks: readonly StrikeMark[] | null): void {
    this.strikes.set(marks)
    this.invalidate()
  }

  /**
   * heimdall's highlight of a picked strike: the parts it hits outlined (a light line on a dark halo, drawn solid or
   * not), the region struck hatched, in the strike marks' frame, and every toolpath but the focus's object in its
   * layers faded back; null clears all three and brings the paths back.
   */
  setCollisionHighlight(h: { outline: readonly string[]; box: { min: readonly [number, number, number]; max: readonly [number, number, number] } | null; focus?: { object: number | null; z: readonly [number, number] | null } | null } | null): void {
    this.dangerIds = h?.outline ?? []
    this.contact.set(h?.box ?? null)
    this.toolpaths.setFocus(h?.focus ?? null)
    this.invalidate()
  }

  setSpot(mark: StrikeMark | null, area?: readonly (readonly [number, number])[] | null): void {
    this.spot.set(mark ? [mark] : null)
    this.spot.setArea(mark ? (area ?? null) : null)
    this.invalidate()
  }

  previewRanges(): PreviewRanges {
    return this.toolpaths.ranges()
  }

  previewLegend(): LegendFeature[] {
    const b = this.toolpaths.buffers
    if (!b) return []
    if (this.summaryFor !== b) {
      this.summary = summarizePreview(b)
      this.summaryFor = b
    }
    const s = this.summary
    if (!s) return []
    return FEATURE_COLORS.filter((f) => (s.featureMm[f.id] ?? 0) > 0).map((f) => ({
      id: f.id,
      label: f.label,
      color: this.theme.featureColors[FEATURE_COLORS.indexOf(f)] ?? f.color,
      timeS: s.featureTimeS[f.id] ?? 0,
      lengthMm: s.featureMm[f.id] ?? 0,
      visible: ((this.featureMask >>> f.id) & 1) === 1,
    }))
  }

  setFeatureVisible(id: number, visible: boolean): void {
    this.featureMask = visible ? this.featureMask | (1 << id) : this.featureMask & ~(1 << id)
    this.toolpaths.setFeatureMask(this.featureMask)
    this.invalidate()
  }

  setVisibleFeatures(ids: readonly number[]): void {
    this.featureMask = ids.reduce((m, id) => m | (1 << id), 0)
    this.toolpaths.setFeatureMask(this.featureMask)
    this.invalidate()
  }

  currentMove(): { segment: number; layer: number; gcodeLine: number } | null {
    return this.toolpaths.currentMove()
  }

  layerMoveCount(layer: number): number {
    const b = this.toolpaths.buffers
    if (!b || layer < 0 || layer >= b.layerCount) return 0
    return (b.layerStart[layer + 1] ?? 0) - (b.layerStart[layer] ?? 0)
  }

  // ---------- stats ----------

  stats(): ViewportStats {
    const frameMs = this.frameMs.values()
    const renderMs = this.renderMs.values()
    const costMs = this.costMs.values()
    const sorted = (costMs.length ? costMs : frameMs.length ? frameMs : renderMs).slice().sort((a, b) => a - b)
    const info = this.renderer.info
    const size = this.pipeline.size
    return {
      backend: 'webgl2',
      gpu: this.gpu,
      quality: this.quality,
      pixelRatio: this.pr,
      width: size.width,
      height: size.height,
      frames: this.frames,
      frameMs,
      renderMs,
      costMs,
      p50: percentile(sorted, 0.5),
      p95: percentile(sorted, 0.95),
      firstFrameMs: this.firstFrameMs,
      firstDrawMs: this.firstFrame.ms,
      objectBuilds: this.objectBuilds,
      startup: { ...this.startup },
      drawCalls: info.render.calls,
      triangles: info.render.triangles,
      segments: this.toolpaths.segmentCount,
      aoOn: this.aoOn,
      motionScale: this.motion.level.scale,
      motionFull: this.motion.full,
      degrade: { ...this.degradeEvents },
      cameraMoving: this.rig.move !== null,
      refiningParts: this.refining,
    }
  }

  resetStats(): void {
    this.frameMs.clear()
    this.renderMs.clear()
    this.costMs.clear()
    this.lastRenderT = 0
  }

  /** Turns the frame probe on or off (see probe.ts). Turning it on starts a fresh measurement. */
  setProbe(on: boolean): void {
    if (on && !this.probe && !this.disposed) this.probe = new FrameProbe(this.renderer)
    else if (!on && this.probe) {
      this.probe.dispose()
      this.probe = null
    }
    this.probe?.reset()
  }

  /** What the frame probe measured since it started or was reset; null while it is off. */
  probeStats(): ProbeStats | null {
    return this.probe?.stats() ?? null
  }

  resetProbe(): void {
    this.probe?.reset()
  }

  setGpuTiming(on: boolean): void {
    this.gpuTiming = on
  }

  dispose(): void {
    if (this.disposed) return
    this.disposed = true
    if (this.veil !== null && this.veil !== 'due') this.veil.remove()
    this.veil = null
    if (this.envTimer) clearTimeout(this.envTimer)
    this.envTimer = 0
    this.compileClock.stop()
    for (const p of this.parked.values()) {
      clearTimeout(p.timer)
      disposeObject(p.entry)
    }
    this.parked.clear()
    this.meshPool?.dispose()
    this.strikes.dispose()
    this.contact.dispose()
    this.clearance.dispose()
    this.pickRings.dispose()
    this.spot.dispose()
    this.painter.dispose()
    this.gizmo.dispose()
    this.cutPreview.detach()
    this.rotRings.dispose()
    this.moveArrows.dispose()
    this.cutRings.dispose()
    this.cutGizmo.dispose()
    this.pushView.dispose()
    this.edgeView.dispose()
    this.opLook.dispose()
    this.sketchLayer.dispose()
    for (const l of this.finishedLayers) l.dispose()
    this.originPlanes.dispose()
    this.dims.dispose()
    this.gizmoLabel?.remove()
    for (const el of this.planeNames) el.remove()
    this.probe?.dispose()
    this.fence.dispose()
    this.probe = null
    this.reveal?.finish()
    this.reveal = null
    this.wisp?.dispose()
    this.wisp = null
    if (this.raf) cancelAnimationFrame(this.raf)
    this.raf = 0
    for (const c of this.cleanups) c()
    this.ro?.disconnect()
    this.resizeSettle.dispose()
    this.io?.disconnect()
    this.controls.dispose()
    for (const o of this.objects.values()) disposeObject(o)
    this.objects.clear()
    this.ghost?.dispose()
    this.toolpaths.dispose()
    this.brim.dispose()
    this.brimRectEl?.remove()
    this.boxRectEl?.remove()
    this.mats.dispose()
    this.pipeline.dispose()
    this.stage.dispose()
    this.listeners.clear()
    this.renderer.dispose()
    this.renderer.forceContextLoss()
  }

  /** Canvas size in CSS pixels, for overlays. */
  get size(): { width: number; height: number } {
    return { width: this.width, height: this.height }
  }
}

/** Room kept for a picked sketch's mark beside it while framing, in pixels: about "Profile" at the tag size. */
const MARK_ROOM_PX = 64

/** How near a click must come to a finished sketch's line to pick it, in pixels. */
const SKETCH_PICK_PX = 8

/** Distance in pixels from a point to a segment on screen. */
function segDistance(x: number, y: number, a: readonly [number, number], b: readonly [number, number]): number {
  const dx = b[0] - a[0]
  const dy = b[1] - a[1]
  const l2 = dx * dx + dy * dy
  const t = l2 > 0 ? Math.min(1, Math.max(0, ((x - a[0]) * dx + (y - a[1]) * dy) / l2)) : 0
  return Math.hypot(x - (a[0] + dx * t), y - (a[1] + dy * t))
}

/** Is the point inside the ring (even-odd)? */
function inside(x: number, y: number, ring: readonly (readonly [number, number])[]): boolean {
  let in_ = false
  for (let i = 0, j = ring.length - 1; i < ring.length; j = i++) {
    const [xi, yi] = ring[i]!
    const [xj, yj] = ring[j]!
    if (yi > y !== yj > y && x < ((xj - xi) * (y - yi)) / (yj - yi) + xi) in_ = !in_
  }
  return in_
}

/** Where a picked sketch's mark goes: just past the top right of its drawing, in its plane. */
function tagSpot(s: SketchScene): V2 {
  let x = -Infinity
  let y = -Infinity
  for (const p of s.paths) for (const q of p.points) {
    x = Math.max(x, q[0])
    y = Math.max(y, q[1])
  }
  return Number.isFinite(x) && Number.isFinite(y) ? [x + 1, y + 1] : [0, 0]
}
