// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// @slicerx/link-client. A PrinterHost that talks to sx-link over its
// localhost WebSocket. The protocol is documented in packages/connect/link/README.md.
import { productName } from '@slicerx/contracts/brand'
import { pakeStart } from './cpace.ts'
import type {
  ApprovalHost,
  ApprovalRequest,
  ApprovalToken,
  DiscoveredPrinter,
  Fleet,
  FleetOptions,
  JobFile,
  PluginManifest,
  PrinterConfig,
  PrinterError,
  PrinterErrorCode,
  PrinterEvent,
  PrinterHardware,
  PrinterHost,
  PrinterInfo,
  PrinterState,
  PrinterStatus,
  RemoteFile,
  SlotSetting,
  FilamentSlot,
  StartOptions,
  ToolheadPlan,
  TunnelProblem,
  TunnelReport,
} from '@slicerx/contracts'

export type LinkErrorCode = PrinterErrorCode | 'bad_request' | 'unauthorized' | 'locked' | 'closed' | 'hub_identity' | 'forbidden'

/** Every failure a link call can report. Carries the `PrinterError` shape. */
export { avcCodecString, createCanvasRenderer, linkCameraStreams } from './camera.ts'
export type { CameraSession, CameraStreams, Renderer, StreamStats } from './camera.ts'
export { pakeAnswer, pakeStart, PAKE_ROLES, type PakeContext, type PakeRole } from './cpace.ts'

export class LinkError extends Error implements Omit<PrinterError, 'code'> {
  readonly code: LinkErrorCode
  /**
   * With `hub_identity` for a pinned hub: the key the program on the port signed this connection with, when its
   * signature verified. The app shows its fingerprint so the person can compare it with `sx-link code` before
   * trusting it. Nothing was sent to that program.
   */
  readonly presentedKey?: string
  /** Structured facts the app attached to a refusal of an app link call (`error.details`). */
  readonly details?: Record<string, unknown>
  constructor(code: LinkErrorCode, message: string, presentedKey?: string, details?: Record<string, unknown>) {
    super(message)
    this.name = 'LinkError'
    this.code = code
    if (presentedKey) this.presentedKey = presentedKey
    if (details) this.details = details
  }
}

/** A file the cloud inbox delivered to the bridge and that waits for the user's approval. */
/** Where the bridge put a secret: in the keychain, or in memory for the session when the keychain refused it. */
export type SecretKept = { kept: 'stored' | 'session' }

export interface InboxDelivery {
  deliveryId: string
  jobId: string
  /** The bridge's printer id (the cloud's `printerLocalId`). */
  printerId: string
  fileName: string
  sha256: string
  bytes: number
  stats: { timeS?: number; filamentG?: number } | null
  /** `awaiting_approval` when listed. Events also report `uploaded`, `printing`, `declined` and `failed`. */
  state: 'awaiting_approval' | 'uploaded' | 'printing' | 'declined' | 'failed'
  message?: string
}

export interface LinkInbox {
  list(): Promise<InboxDelivery[]>
  decline(deliveryId: string): Promise<void>
  /** Called for each new delivery and each state change. Returns an unsubscribe function. */
  onDelivery(cb: (d: InboxDelivery) => void): () => void
  /**
   * Uploads a delivered file to its printer. The approval token must cover `printer.upload` with
   * `{printerId, name, sha256}` of the delivery; then call `start` with the returned file.
   */
  uploadDelivery(printerId: string, deliveryId: string, token: ApprovalToken): Promise<RemoteFile>
}

/** Where a printer test got to. `ok: null` means the step never ran because an earlier one failed. */
export interface PrinterTestStep {
  id: 'reach' | 'sign_in' | 'read_state' | 'read_temperatures'
  ok: boolean | null
}

/**
 * The outcome of `testPrinter`. `cause` is one of `unreachable` (nothing answered: wrong address or
 * port, printer off, blocked), `auth` (it answered and refused the code or key), `timeout`,
 * `protocol` (it answered something unexpected), `not_supported` or `bad_request` (not a local address).
 * The bridge cannot tell LAN mode being off, a wrong port or a certificate problem from `unreachable`.
 */
export type AuthNeed = 'not_trusted' | 'key_wrong' | 'login_required'

export interface PrinterTestResult {
  ok: boolean
  state?: PrinterState
  cause?: 'unreachable' | 'auth' | 'timeout' | 'protocol' | 'not_supported' | 'bad_request'
  message?: string
  /** On a failure: the words to show are keyed by this (`tls`, `auth`, `timeout` or `other`), never by `message`. */
  kind?: 'tls' | 'auth' | 'timeout' | 'other'
  /** On a failure: the raw error, for Copy details and reports only. */
  details?: string
  /** Bambu Lab: whether Bambu Lab's CA issued the printer's certificate for its serial. Recorded, never refusing. */
  certificate?: { verified: boolean; detail: string }
  /** A refused sign-in, when the printer said why (Moonraker): no key and not trusted, a wrong key, or a user login required. */
  authNeed?: AuthNeed
  /** Through an Obico tunnel: what the tunnel refused (`no_access`, `access_removed`, `data_limit`, ...). */
  tunnelProblem?: TunnelProblem
  steps: PrinterTestStep[]
  /** First nozzle and bed temperature, rounded, after a passing test. */
  nozzleC?: number
  bedC?: number
  /** What the printer reported about itself: model, firmware, nozzles and filament units. */
  hardware?: PrinterHardware
}

export type { DiscoveredPrinter }

/**
 * What the hub knows about a printer's build plate. `clear`: someone confirmed the plate was
 * removed and no job ran since. `not_cleared`: the last job ended and nobody confirmed it.
 * `unknown`: never watched, or the hub was not watching for a while. `busy`: a job is running.
 */
export type BedStateName = 'clear' | 'not_cleared' | 'unknown' | 'busy'

export interface BedInfo {
  printerId: string
  state: BedStateName
  /** True when a local Print click must ask "Is the build plate clear?" first. False only for `clear`. */
  askOnPrint: boolean
  /** The job the printer last reported. */
  lastJob?: string
  /** When the last job was seen ending, ISO 8601. */
  endedAt?: string
  /** When someone last confirmed the plate clear, ISO 8601. */
  confirmedAt?: string
  /** Moves whenever a job starts or the printer went unwatched. `device.skipObject` sends the one read with the list. */
  epoch: number
}

export interface LocalPrintResult {
  file: RemoteFile
  started: true
  bed: BedInfo
}

export type QueueItemState = 'waiting' | 'awaiting_approval' | 'approved' | 'needs_bed' | 'started' | 'expired' | 'canceled' | 'failed'

/** A plate the hub holds and starts itself, with the app closed. */
export interface QueueItem {
  id: string
  printerId: string
  name: string
  kind: JobFile['kind']
  sha256: string
  bytes: number
  opts: StartOptions
  title?: string
  /** Scheduled start, ISO 8601 (and `startAfterMs`). Absent: start when its turn comes. */
  startAfter?: string
  startAfterMs?: number
  addedAt: string
  state: QueueItemState
  message?: string
  /** The approval card waiting for an answer. */
  requestId?: string
  /** Until when the standing approval holds, ISO 8601. */
  approvedUntil?: string
}

/**
 * Something the phone should hear about. `finished`, `failed`, `canceled`, `paused` (the printer
 * may have paused itself, such as a filament runout) and `error` come from the printer's state;
 * `approval_waiting` when the hub raised a card (`requestId`).
 */
export interface HubAlert {
  printerId: string
  kind: 'finished' | 'failed' | 'canceled' | 'paused' | 'error' | 'approval_waiting'
  at: string
  jobName?: string
  message?: string
  requestId?: string
}

/** The opt-in LAN listener for phones: a byte pipe, all pairing cryptography stays in the app. */
export interface LinkPair {
  /**
   * Starts or stops the listener (`0.0.0.0`, `/pair` only). Stopping closes every phone connection.
   * Starting resolves with the port and this machine's addresses for the QR code: private IPv4 first,
   * then link-local IPv6 with the interface as zone (`fe80::1%en0`). Loopback and tunnels are left out.
   * `advertised` is true when the listener is also announced as `_slicerx._tcp` over mDNS, so a phone can
   * find it without the addresses. The announcement stops with the listener.
   */
  listen(enabled: boolean, port?: number): Promise<{ listening: boolean; port?: number; addresses?: string[]; advertised?: boolean }>
  /** Sends a text frame (at most 1.5 MB) to one phone connection. */
  send(conn: string, frame: string): Promise<void>
  close(conn: string): Promise<void>
  /** A text frame from a phone. Returns an unsubscribe function. */
  onFrame(cb: (conn: string, frame: string) => void): () => void
  /** A phone connection ended. Returns an unsubscribe function. */
  onClosed(cb: (conn: string) => void): () => void
}

/** One camera frame as the bridge sends it. H.264 is Annex B (start code delimited NAL units). */
export interface CameraFrame {
  kind: 'jpeg' | 'h264'
  /** Decoding can start here. Always true for JPEG. */
  key: boolean
  stream: number
  /** Bridge clock, milliseconds since the epoch, when the frame arrived from the printer. */
  capturedAt: number
  data: Uint8Array
}

/**
 * What a stream's camera feed is doing (`camera.status`). `retrying`: the camera dropped the
 * connection or stopped, and the bridge tries again in `retryInMs` (try `attempt`, `reason` in
 * plain words), for as long as the stream is open. `live`: the camera is open. `failed`: it will not
 * open by waiting (`reason`); the stream ends.
 */
export interface CameraStatus {
  state: 'live' | 'retrying' | 'failed'
  attempt?: number
  retryInMs?: number
  reason?: string
  /** `retrying` only: the camera closed several connections in a row, so the bridge leaves it alone until the next try. */
  busy?: boolean
}

/** What the bridge is doing for one stream, about once a second. */
export interface CameraStats {
  fps: number
  kbps: number
  /** Frames the bridge dropped because this client was behind. */
  dropped: number
  /** The quality in force. The bridge lowers it on its own when the client falls behind. */
  quality: 'low' | 'medium' | 'high'
}

export interface CameraProbe {
  ok: boolean
  kind: 'jpeg' | 'h264' | null
  firstFrameMs: number | null
  fps: number
  kbps: number
  /** A quality to start the player at. Not a measurement when `busy`. */
  recommended: 'low' | 'medium' | 'high'
  /**
   * The probe did not look, and `ok` is false: another probe of this printer was running (`probe`), a
   * live view or still was reading its camera (`stream`), or the camera is left alone for a while after
   * closing several connections in a row (`held`, for `retryInMs`). Start at the quality you wanted.
   */
  busy?: boolean
  busyWith?: 'probe' | 'stream' | 'held'
  retryInMs?: number
}

export interface CameraHandle {
  readonly stream: number
  /** The quality in force when the stream opened. */
  readonly quality: 'low' | 'medium' | 'high'
  onFrame(cb: (f: CameraFrame) => void): () => void
  onStats(cb: (s: CameraStats) => void): () => void
  /** The source ended (camera off, printer gone). */
  onEnded(cb: () => void): () => void
  /** The feed's state now, then each change. */
  onStatus(cb: (s: CameraStatus) => void): () => void
  /** `auto` starts high and lets the bridge step down when this client cannot keep up. */
  setQuality(q: 'low' | 'medium' | 'high' | 'auto'): Promise<void>
  /** `reason`, in plain words, goes to the bridge's connection log. */
  close(reason?: string): Promise<void>
}

/** An ONVIF camera heard on the local network. `cameraUrl` goes into a printer's `PrinterConfig.cameraUrl`. */
export interface DiscoveredCamera {
  host: string
  port: number
  name?: string
  hardware?: string
  cameraUrl: string
}

export interface LinkCamera {
  /**
   * Scans the local network for ONVIF cameras (a WS-Discovery probe). Only call it when the user starts
   * a scan. `timeoutMs` is 300 to 10000 (default 3000).
   */
  discover(timeoutMs?: number): Promise<DiscoveredCamera[]>
  /** Rejects with `not_supported` when the printer has no camera stream. */
  /**
   * `jpegOnly` is for clients that cannot decode H.264 (the phone, through the app): the hub decodes
   * key frames of H.264 cameras to JPEG and leaves the other frames out, or ends the stream with
   * `reason: "codec"` where it has no decoder.
   */
  open(printerId: string, opts?: { quality?: 'low' | 'medium' | 'high' | 'auto'; jpegOnly?: boolean }): Promise<CameraHandle>
  /** Looks at the camera without streaming to the client. */
  probe(printerId: string, windowMs?: number): Promise<CameraProbe>
  /**
   * Passes a WebRTC offer (video, recvonly, ICE candidates already gathered) to the printer's camera
   * service and returns its answer SDP. Only the signaling goes through the bridge; media flows between
   * the browser and the camera directly, so it works only where the browser can reach the printer.
   * Rejects with `not_supported` when the camera has no WebRTC service.
   */
  webrtc(printerId: string, offerSdp: string): Promise<string>
  /**
   * One still for the assistant or a failure detector: the printer's snapshot when it has one, else
   * the first JPEG frame of its live stream. Null when the printer has no camera; rejects with
   * `not_supported` for a camera that sends only H.264 and has no snapshot.
   */
  grab(printerId: string): Promise<CameraStill | null>
}

export interface CameraStill {
  contentType: string
  data: Uint8Array
  /** ISO 8601 UTC. */
  capturedAt: string
  source: 'snapshot' | 'stream'
}

/** One change to a running print. The hub refuses values outside the safe limits (`adjust.limits`). */
export type PrintAdjustment =
  | { kind: 'fan'; fan: 'part' | 'aux' | 'chamber'; percent: number }
  | { kind: 'speed'; percent: number }
  | { kind: 'nozzle'; celsius: number }
  | { kind: 'bed'; celsius: number }

/** What a change may be on this printer right now. `null` ranges cannot be changed now. */
export interface AdjustLimits {
  running: boolean
  fan: { fans: ('part' | 'aux' | 'chamber')[]; min: 0; max: 100 }
  speed: { min: number; max: number } | { levels: number[] }
  nozzle: { min: number; max: number } | null
  bed: { min: number; max: number } | null
}

/** A file stored on the printer. `modified` is seconds since the epoch. */
export interface StoredFile {
  path: string
  name: string
  size?: number
  modified?: number
}

/** One print from the printer's own history. */
export interface PrintRecord {
  name: string
  outcome: 'completed' | 'canceled' | 'failed'
  detail?: string
  startedAt?: number
  durationS?: number
  filamentMm?: number
}

/** An object of the running print that can be skipped. `id` is what `skip` takes. */
export interface PrintObject {
  id: string
  name: string
  skipped: boolean
  center?: [number, number]
  polygon?: [number, number][]
}

/** What the printer reports as wrong, in plain words. */
export interface PrinterIssue {
  code: string
  severity: 'fatal' | 'serious' | 'common' | 'info'
  module: string
  text: string
  /** Where the maker explains this code. */
  helpUrl?: string
  /** Left over from a job that is no longer running: history, not a problem now. */
  stale?: boolean
}

/**
 * The camera guard tripped on a printer (`watch.guard`): a hand while it printed, or something on the plate before a
 * print. `state` is `paused` (the hub paused it), `alert` (it could not: `monitorOnly` when the printer takes no
 * commands, a Bambu Lab printer with Developer Mode off), `blocked` (a start from SlicerX was held), or `clear` (the
 * card is answered). The frame is read with `watch.evidence`.
 */
export interface GuardTrip {
  printerId: string
  kind?: 'hand' | 'plate'
  state: 'paused' | 'alert' | 'blocked' | 'clear'
  at: string
  /** The spot, left, top, right, bottom from 0 to 1, when the guard could tell. */
  box?: [number, number, number, number]
  note?: string
  confidence?: number
  monitorOnly?: boolean
  /** A plate check: who started the print. */
  startedBy?: 'slicerx' | 'printer'
  /** A plate check: when the empty-plate picture it compared with was taken. */
  plateFrom?: string
  /** When the frame behind the trip was taken. */
  capturedAt?: string
  /** The person answered it (dismissed, the plate checked clean, a spot marked fine) while the print stays paused: the card stays with Resume. */
  answered?: boolean
  /** How it was answered: dismissed, `clear` (a new look found nothing; the spot is dropped), `fine` (a spot marked as a plate mark) or `off`. */
  answeredBy?: 'dismissed' | 'clear' | 'fine' | 'off'
}

/** Why the remote start rule refuses, as the hub words it. */
export type RemoteStartReason = 'off' | 'guard_off' | 'plate_missing' | 'plate_stale' | 'plate_failed' | 'plate_not_compared' | 'plate_frozen' | 'no_answer' | 'bed_answer' | 'heat_pending' | 'heat_unknown' | 'chamber' | 'too_hot' | 'start_late'

/** One printer's remote start setting and its last plate check (no picture). */
export interface RemoteStartRow {
  printerId: string
  enabled: boolean
  /** Highest nozzle and bed temperature a start from afar may heat to, in °C. */
  maxNozzleC: number
  maxBedC: number
  /** The printer catalog's own limits for this model, in °C; the setting never goes above them. Null when the catalog does not know the model. */
  catalogMaxNozzleC: number | null
  catalogMaxBedC: number | null
  /** The camera guard watches this printer; without it no plate check can pass. */
  guard: boolean
  /** The last answered plate check, or null. `passes` says whether a start from afar could rely on it now. */
  plateCheck: { checkedAt: string; clear: boolean | null; compared: boolean; passes: boolean; reason: RemoteStartReason | null } | null
}

export interface RemoteStartState {
  printers: RemoteStartRow[]
  /** How old a plate check may be for a start from afar, in seconds. */
  plateWindowSeconds: number
  /** The longest from an approval from afar to the start command, in seconds. */
  startWithinSeconds: number
  /** A file that heats a chamber never starts from afar. */
  chamber: 'never'
}

/** What the guard knows: current trips, printers it is off for, empty-plate picture times, and whether a detector is connected. */
export interface GuardState {
  trips: Record<string, GuardTrip>
  off: string[]
  plates: Record<string, string>
  detector: boolean
}

/** A still the print watch hands a failure detector while a printer prints. */
export interface WatchFrame {
  subscription: number
  printerId: string
  /** The printer's state, layer and layer count when the frame was taken, so a detector needs no status calls. */
  state?: string
  layer?: number | null
  layerCount?: number | null
  contentType: string
  data: Uint8Array
  capturedAt: string
  source: 'snapshot' | 'stream'
}

/** Work an agent's person-only card carries; the hub runs it after a person approves. */
export type AgentWork =
  | { kind: 'print'; printerId: string; file: JobFile; opts?: StartOptions }
  | { kind: 'resume'; printerId: string }
  | { kind: 'gcode'; printerId: string; line: string }
  /** Home every axis under the hub's home rules (printer state and plate), checked when the person approves. */
  | { kind: 'home'; printerId: string }
  /** A filament change (M600): mid-print as it is, on an idle or finished printer under the plate rule. */
  | { kind: 'filament_change'; printerId: string }
  | { kind: 'adjust'; printerId: string; change: PrintAdjustment }
  /** Skip one object of the running print (`objects.list` ids). `epoch` is the running print's (`bed.state`), and is hashed. */
  | { kind: 'skip'; printerId: string; id: string; epoch: number }
  /**
   * Set one filament slot while no print runs, hashed as the app's own slot write (`printer.adjust`
   * `{printerId, slot: setting}`). A person approves it in the app; phones away from home never list it.
   */
  | { kind: 'slot'; printerId: string; setting: SlotSetting }
  /** A connected app's tool a person has to approve, by its bare name (`call_service`). */
  | { kind: 'plugin'; pluginId: 'spoolman' | 'home-assistant'; tool: string; input: Record<string, unknown> }

export interface ApprovalDone {
  requestId: string
  printerId: string
  ok: boolean
  code?: string
  message?: string
}

/**
 * A card was answered (`approval.resolved`), by whichever client answered it: an app window, a paired
 * phone over the relay, a partner app (its own pause or cancel, `by` is its name) or the agent that raised it.
 */
export interface ApprovalResolved {
  requestId: string
  decision: 'granted' | 'denied'
  via: 'app' | 'phone' | 'partner' | 'agent'
  by?: string
}

/** Which alerts a phone wants pushed. Same names as the phone's notification settings. */
export interface PushPrefs {
  printDone: boolean
  printFailed: boolean
  attention: boolean
  approvals: boolean
}

/**
 * Phone alerts while the app is closed. The hub posts them to Expo with fixed text that names no
 * file, model or printer; `data` carries `{kind, printerId?, requestId?}` for routing a tap.
 */
export interface HubSettings {
  experimentalConnectors: boolean
  /** Let agents use the project open in the app (the app link). Off until the person turns it on. Absent on an older hub. */
  appLink?: boolean
  /** Printers the watch may pause on its own when a detector is at least 80 % sure. Set with `watch.setAutoPause`. */
  watchAutoPausePrinters: string[]
  /** Bed masks per printer. Set with `watch.setMask`. */
  watchMasks: Record<string, [number, number][]>
}

/** One push registration as the hub lists it: never the token, only its last six characters. */
export interface PushRegistration {
  tokenEnd: string
  platform: 'ios' | 'android'
  prefs: PushPrefs
  tag?: string
  createdAt: string
  /** `expo` for our phones and partner Expo tokens; `apns` or `fcm` for a partner token sent through its gateway. */
  provider: 'expo' | 'apns' | 'fcm'
  /** The partner app name, for a partner phone's own token. */
  partner?: string
  /** The partner gateway's host name, for `apns` and `fcm`. */
  gatewayHost?: string | null
  /** Pushes this partner phone had in the last hour. */
  sentThisHour?: number
  /** A partner phone gets approval alerts only while this is true (it may approve). */
  mayApprove?: boolean
}

/** What a client reads back about phone alerts (`push.status`, `slicerx_push_status`). */
export interface PushStatus {
  /** Whether the hub posts pushes at all. */
  sending: boolean
  registrations: PushRegistration[]
  own: number
  partners: number
  limits: { partnerPushesPerHour: number; partnerRegistrations: number; registrations: number }
}

export interface LinkPush {
  /** `token` is the phone's Expo push token. `tag` is an opaque id (the pairing id) for `unregister({tag})`. */
  register(reg: { token: string; platform: 'ios' | 'android'; prefs: PushPrefs; tag?: string }): Promise<void>
  /**
   * App only: a partner phone on the LAN registered its own token with the app's pairing host, which hands it
   * over with that pairing's id (`tag`), its partner name and whether it may approve. Delivered through the
   * partner's own push project (Expo) or gateway (APNs, FCM); the hub never holds a partner's keys.
   */
  registerPartner?(reg: { provider: 'expo' | 'apns' | 'fcm'; token: string; platform: 'ios' | 'android'; prefs: PushPrefs; gateway?: string; tag: string; partner: string; approvals: boolean }): Promise<void>
  /** App only: whether a partner phone (by its pairing id) may approve now, so approval alerts follow Devices. */
  partnerApprovals?(tag: string, approvals: boolean): Promise<void>
  /** Removes by token, or every registration with the tag (a revoked pairing). Resolves with the count. */
  unregister(by: { token?: string; tag?: string }): Promise<number>
  /** Tokens are not returned, only their last six characters. */
  list(): Promise<PushRegistration[]>
  /** Whether the hub sends, every registration and the partner limits. Readable by agents. */
  status(): Promise<PushStatus>
}

/** A partner phone the hub answers over the relay (`partners.devices`, `slicerx_partner_devices`). Never a key. */
export interface PartnerDevice {
  pairingId: string
  /** The partner app name the phone paired under. */
  partner: string
  /** The phone's own name and platform. */
  name: string
  platform: string
  rights: { request: boolean; approve: boolean }
  addedAt: string
  online: boolean
  /** Relay bytes this partner app used today, over all its phones (kept by name across restarts). */
  relayBytesToday: number
  /** The partner app key the person linked this phone to in Devices; only it opens partner routes. */
  partnerKeyId?: string | null
  push: { provider: 'expo' | 'apns' | 'fcm'; platform: 'ios' | 'android' } | null
}

export interface PartnerDevices {
  /** Whether remote access is on, so partner phones reach the hub away from home. */
  remoteAccess: boolean
  devices: PartnerDevice[]
  limits: { partnerPhones: number; relayBytesPerDay: number }
}

/** A device's public pair identity (`PublicIdentity` in packages/pair). */
export interface PairIdentity {
  deviceId: string
  name: string
  platform: string
  signPub: string
  dhPub: string
}

/** The relay's answer to `quota`: bytes this UTC month, sent plus received. */
export interface RemoteQuota {
  tier: 'account' | 'anonymous'
  used: number
  cap: number
  resetsAt: number
  connections: number
  maxConnections: number
  framesPerSecond?: number
  bytesPerMinute?: number
  maxBody?: number
  /** The relay's partner route caps and this account's use of them today (UTC). Absent on an older relay. */
  partner?: PartnerRouteRelayCaps
}

/** The relay's caps on partner routes (sx-relay `--partner-*`), and the account's use of them. */
export interface PartnerRouteRelayCaps {
  /** Partner routes this account has open on the relay now, and the most it may. */
  routes: number
  maxRoutes: number
  /** Partner route bytes this account moved today (UTC), and the daily cap over all its routes. */
  usedToday: number
  capPerDay: number
  /** Bytes one route may carry in a UTC day, both directions. */
  routeCapPerDay: number
  /** A route that carries nothing this long closes. */
  idleSeconds: number
}

/** One partner route as the hub lists it: sizes and times, never the bytes or the relay routes. */
export interface PartnerRoute {
  routeId: string
  /** The partner app, by the name its partner key was made with. */
  app: string
  pairingId: string
  /** The phone's name, as it paired. */
  phone: string | null
  state: 'opening' | 'open'
  /** Unix milliseconds. */
  openedAt: number
  lastAt: number
  /** Payload bytes from the phone, and to it. */
  bytesIn: number
  bytesOut: number
  /** Frames on the route that were not its sealed bytes, refused and dropped. */
  refused: number
}

export interface PartnerRouteList {
  routes: PartnerRoute[]
  caps: { maxRoutes: number; maxChunkBytes: number; relay: PartnerRouteRelayCaps | null }
}

/** Why a partner route closed. */
export type PartnerRouteClosedReason =
  | 'closed'
  | 'closed_by_owner'
  | 'desktop_gone'
  | 'unpaired'
  | 'remote_off'
  | 'idle'
  | 'route_cap'
  | 'account_cap'
  | 'signed_out'
  | 'relay_closed'
  | 'relay_refused'
  | 'relay_timeout'

export interface RemoteStatus {
  enabled: boolean
  relay: string | null
  connected: boolean
  sessions: number
  pairings: number
  lastError: string | null
  /** The relay accepted the account session: the account's limits and monthly cap apply. */
  signedIn: boolean
  quota: RemoteQuota | null
}

/** An agent's call on the open project, as the hub hands it to the app hosting the link. */
export interface AppLinkCall {
  callId: number
  method: string
  args: Record<string, unknown>
  client: { id: string; name: string }
}

/** A paired phone's answer to the question mimir waits on, handed to the app (`appLink.phoneAnswer`). Answer it with `reply`. */
export interface AppLinkPhoneAnswer {
  callId: number
  answer: { sessionId: string; askId: string; choiceId: string | null }
  phone: { deviceId: string | null; name: string }
}

/** mimir's question as the app hands it to approver phones (`mimir.questions` in the pair protocol). */
export interface AppLinkMimirState {
  /** A chat that can take an answer is open; false reads as SlicerX closed on phones. Absent means true. */
  live?: boolean
  waiting: { v: number; sessionId: string; askId: string; title: string; question: string; choices: { id: string; label: string }[]; at: number } | null
  ended?: { askId: string; choiceId: string | null; by: 'app' | 'phone'; name?: string }
}

/** The hub asks the person whether a client may use the open project. */
export interface AppLinkAsk {
  askId: number
  clientId: string
  /** The name the agent gave itself when it was connected: show it as its claim, not as fact. */
  name: string
  /** When the person connected it. */
  createdAt: string
}

/** A remembered agent and what the person allowed it on the open project (null: not asked yet). */
export interface AppLinkGrant {
  clientId: string
  name: string
  rights: 'read' | 'edit' | null
  grantedAt: string | null
  /** The person said no since the hub started. */
  denied: boolean
}

export type AppLinkDecision = 'allow' | 'read' | 'deny'

/** A key the hub remembers, as Settings, Devices lists it. Never the key itself. */
export interface RememberedClient {
  id: string
  name: string
  role: 'app' | 'agent' | 'watch'
  /** A partner app's key (absent on an older hub). */
  partner?: boolean
  createdAt: string
  lastSeenAt: string | null
}

/** What a remote agent needs, from `clients.create(name, 'agent', { remote: true })`. Shown once. */
export interface RemoteAgentAccess {
  pairingId: string
  deviceKey: string
  relay: string | null
  host: PairIdentity | null
  hubKey: string
}

export interface LinkHost extends PrinterHost {
  /** Live camera video. Streams end when this connection closes. */
  camera: LinkCamera
  /** Phone pairing over the LAN. The listener stops when this connection closes. */
  pair: LinkPair
  /** Cloud deliveries. Errors with `not_supported` when the bridge runs without `--inbox-url`. */
  inbox: LinkInbox
  /**
   * The bridge's approval broker. `grant` belongs in the approval card's button handler and
   * nowhere else; the bridge trusts a paired client to keep to that.
   */
  approvals: ApprovalHost & {
    /**
     * Grant from the approval card, saying whether the card asked "Is the build plate clear?" and
     * the person said yes. Starts from a card (Pilot, MCP, phone, inbox, queue, schedule) are refused
     * with `bed_check` without it. A card the hub raised for a queued or scheduled plate resolves to
     * `{queued: true}` instead of a token: the hub keeps the approval and starts the plate itself.
     */
    grantWith(requestId: string, opts: { bedClear: boolean }): Promise<ApprovalToken | { queued: true; itemId: string; notBefore: string; approvedUntil: string }>
    /** Cards waiting for an answer, including the ones the hub raised. */
    pending(): Promise<ApprovalRequest[]>
    /** A card the hub raised (queued plate whose turn came, scheduled plate). */
    onRequest(cb: (r: ApprovalRequest) => void): () => void
    /** A card was answered, on this connection or another. App connections only. */
    onResolved(cb: (r: ApprovalResolved) => void): () => void
    /**
     * For agents (MCP): registers a card that only a person may answer (start, resume, G-code,
     * adjust) together with its work. The hub checks that the card's actions are exactly the work's,
     * shows the card in the app and on phones, and runs the work itself once a person approves; the
     * agent never gets the token. Watch `onApprovalDone` for the outcome.
     */
    registerWork(request: ApprovalRequest, work: AgentWork): Promise<{ registered: true; answeredIn: 'app' | 'here' }>
  }
  /** How agent work ended after a person answered its card (`approvals.registerWork`). */
  onApprovalDone(cb: (d: ApprovalDone) => void): () => void
  /**
   * The person pressed Print in the Print sheet: uploads and starts in one call, with no approval
   * card (the click is the approval). Rejects with `LinkError('bed_check')` when the sheet has to ask
   * "Is the build plate clear?" first (check `bed.state(printerId).askOnPrint` to ask up front);
   * call again with `bedClear: true` once the person says yes. Rejects with `busy` while a job runs, and with
   * `plate_check` when the camera guard saw something on the plate (`plateOk: true` is "start anyway").
   */
  printLocal(printerId: string, file: JobFile, opts?: StartOptions, bedClear?: boolean, objects?: PrintObject[], plateOk?: boolean): Promise<LocalPrintResult>
  bed: {
    state(printerId: string): Promise<BedInfo>
    /** "Plate removed": the person cleared the plate. Rejects with `busy` while a job runs. */
    confirmClear(printerId: string): Promise<BedInfo>
    onChange(cb: (b: BedInfo) => void): () => void
  }
  /** Plates the hub starts itself: queued (approved on their turn) or scheduled (approved now). */
  queue: {
    /** `startAfter` (ISO 8601 UTC, up to 7 days ahead) schedules it; the result then carries the card to show now. */
    add(printerId: string, file: JobFile, opts?: { startOptions?: StartOptions; startAfter?: string; title?: string }): Promise<{ item: QueueItem; request?: ApprovalRequest }>
    list(): Promise<QueueItem[]>
    remove(id: string): Promise<void>
    /**
     * Asks a person to start a plate already in the queue, now: the hub raises its card (or returns the one
     * waiting). App, agents and partner apps; only a person answers it. `busy` while a print is on the plate,
     * `bad_state` for a scheduled plate or one that left the queue.
     */
    start(itemId: string): Promise<{ item: QueueItem; request?: ApprovalRequest }>
    onChange(cb: (item: QueueItem | { id: string; removed: true }) => void): () => void
  }
  /**
   * Remote start: whether an approver phone may start a print on a printer from afar after a fresh plate
   * check. `get` for the app and agents; `set` for the app only (audited). Off by default.
   */
  remoteStart: {
    get(printerId?: string): Promise<RemoteStartState>
    set(printerId: string, enabled: boolean, limits?: { maxNozzleC?: number; maxBedC?: number }): Promise<RemoteStartRow>
  }
  /** Alerts for push notifications: job finished, failed, paused, a card waiting. */
  onAlert(cb: (a: HubAlert) => void): () => void
  /** Phone push registrations (Expo). */
  push: LinkPush
  /** Partner phones the hub answers over the relay, read only (agents too). */
  partners: { devices(): Promise<PartnerDevices> }
  /**
   * Remembered clients (Settings, Devices), app only. `create` makes a key for an AI agent, a
   * partner app (`partner: true`, role agent) or a failure detector: it is in this reply once and
   * never again. `revoke` also closes the client's open connections.
   */
  /**
   * The app link: agents use the project open in the app. `call` is the agent's side (`app.call`, a method from the
   * hub's pinned list). The rest is the app's: `host` makes this connection the one that answers, `onCall` and
   * `onAsk` hear calls and questions, `reply` and `answer` send the answers, and `grants` and `revoke` back Settings.
   */
  appLink: {
    call<T = unknown>(method: string, args?: Record<string, unknown>, opts?: { timeoutMs?: number }): Promise<T>
    host(): Promise<{ on: boolean; origin?: string | null }>
    onCall(cb: (c: AppLinkCall) => void): () => void
    onAsk(cb: (a: AppLinkAsk) => void): () => void
    /** A question ended on the hub (answered, timed out, the link turned off or the client revoked). */
    onAskEnded(cb: (askId: number) => void): () => void
    reply(callId: number, out: { ok: true; value: unknown } | { ok: false; code: string; message: string; details?: Record<string, unknown> }): Promise<void>
    answer(askId: number, decision: AppLinkDecision): Promise<void>
    /** Paired phones answering mimir's question; reply with `reply(callId, ...)`. Only the link's host hears them. */
    onPhoneAnswer(cb: (a: AppLinkPhoneAnswer) => void): () => void
    /** Tells approver phones what mimir waits on now. Only the link's host may. */
    mimirState(state: AppLinkMimirState): Promise<void>
    grants(): Promise<AppLinkGrant[]>
    revoke(clientId: string): Promise<void>
  }
  clients: {
    /** `clientKey` for a local client; a remote agent (`remote: true`) gets only `remote`, its relay pairing. */
    create(name: string, role: 'agent' | 'watch', opts?: { remote?: boolean; partner?: boolean }): Promise<{ clientId: string; clientKey?: string; role: 'agent' | 'watch'; partner?: boolean; remote?: RemoteAgentAccess }>
    /** `lastSeenAt` is null for a partner key nobody has used yet. */
    list(): Promise<RememberedClient[]>
    revoke(clientId: string): Promise<void>
  }
  /**
   * Remote access, app only: the hub answers paired phones and remote agents over the relay, also
   * while the app is closed. `configure` needs a `wss://` relay and the app's pair identity, which
   * phones pinned. While it is on, the app's own pair host must not answer the pairing routes.
   */
  remote: {
    status(): Promise<RemoteStatus>
    /** `hostDh` is the identity's static X25519 secret (base64url); session keys mix it in, so the hub needs it to answer phones. */
    configure(o: { enabled: boolean; relay?: string; host?: PairIdentity; hostDh?: string }): Promise<RemoteStatus>
    /** Asks the relay for a fresh quota; the status as it stands (the new quota follows shortly). */
    quota(): Promise<RemoteStatus>
    /**
     * A relay token for the relay's account tier: a short-lived JWT with audience `sx-relay`, minted
     * for the signed-in account by the backend (`relayTokenSource` in @slicerx/pair). Never the
     * account's own session: the hub refuses any other audience. The hub keeps it in the secret
     * store and never returns it; call again with each fresh token, and with null on sign-out (the
     * hub then uses the anonymous tier and reports `signedIn: false` at once).
     */
    setToken(token: string | null): Promise<RemoteStatus>
    /** The relay's quota as the hub hears it: on connect, every five minutes and after `quota()`. */
    onQuota(cb: (q: RemoteQuota) => void): () => void
    pairings: {
      /** `partner`: a partner phone's app name (bound into its pairing by @slicerx/pair). Phones only. */
      put(p: { pairingId: string; deviceKey: string; kind: 'phone' | 'agent' | 'partner_phone'; peer: PairIdentity; rights?: { request?: boolean; approve?: boolean }; partner?: string }): Promise<{ saved: boolean }>
      remove(pairingId: string): Promise<{ removed: boolean }>
      /**
       * App only: links a partner phone to one partner app key by id (null unlinks). Only that key opens partner routes
       * to it. A key named otherwise than the phone is refused with `mismatch` unless `mismatchOk` (the person said yes).
       */
      link(pairingId: string, clientId: string | null, opts?: { mismatchOk?: boolean }): Promise<{ linked: boolean }>
      list(): Promise<{ pairingId: string; kind: 'phone' | 'agent'; peer: PairIdentity; rights: { request: boolean; approve: boolean }; addedAt: number; clientId?: string; partner?: string; partnerClient?: string }[]>
      /**
       * The app's full list of phone pairings: the hub removes every phone pairing not in it (agents stay).
       * An empty list is refused while the hub holds phones unless `removeAll` is set, so a pair store that
       * did not open cannot unpair every phone.
       */
      sync(pairingIds: string[], opts?: { removeAll?: boolean }): Promise<{ removed: string[] }>
    }
    /** A phone removed itself over the relay (`pairing.revoke`); forget it here too. */
    onPairingRevoked(cb: (pairingId: string) => void): () => void
  }
  /**
   * Partner routes (docs/integrators/partner-route.md): a partner app's sealed byte stream to its own
   * paired phone over the relay. A partner key opens, sends on and closes its own; the app lists and
   * closes any (Settings, Devices); an agent lists them. The route carries bytes only, never a hub method.
   */
  partnerRoutes: {
    list(): Promise<PartnerRouteList>
    close(routeId: string): Promise<{ closed: boolean }>
    /** Partner key only. Resolves once the relay accepted the route. */
    open(app: string, pairingId?: string): Promise<{ routeId: string; app: string; pairingId: string; state: 'open' }>
    /** Partner key only, on a route this connection opened. At most `caps.maxChunkBytes` per call. */
    send(routeId: string, data: Uint8Array): Promise<{ sent: number }>
    /** Bytes from the phone, on a route this connection opened. */
    onData(cb: (routeId: string, data: Uint8Array) => void): () => void
    onClosed(cb: (routeId: string, reason: PartnerRouteClosedReason) => void): () => void
    /** The app: a route opened or closed (ids and names only). */
    onChanged(cb: (c: { routeId: string; app: string; state: 'open' | 'closed' }) => void): () => void
  }
  /**
   * The device page. `files`, `history`, `issues` and `objects` only read. `jog`, `home`, `skipObject` and
   * `startFile` are for the app (an agent or the watch gets `forbidden`, and over remote access they
   * are `not_supported`). `jog` moves the head 0.1 to 10 mm while the printer is idle or finished and rejects
   * with `out_of_range` outside the limits, `not_homed` for an unhomed axis, `position_unknown` for Z
   * down on a printer that does not report the head position, and `bed_check` for Z down unless the hub
   * knows the plate is clear, the print start rule. `home` sends `G28` while the printer is idle or finished
   * (`bad_state` otherwise) and rejects with `bed_check` under the same plate rule. A `bed_check` refusal
   * carries `details.epoch`, the bed epoch the question is about; `plateClear` with that `epoch` answers it
   * for that call only, and it is not recorded as a clear plate. `skipObject` needs a running print and the bed `epoch` read with the list
   * (`job_changed` when another print started since). On printers that cannot list objects (Bambu
   * Lab), `objects` lists the plate `printLocal` sent with `objects`, and is `not_supported` for
   * prints sent some other way. `startFile` prints a
   * file already on the printer: it rejects with `unverified_file` for a file this hub did not
   * upload until called again with `unverifiedOk: true`, and with `bed_check` like `printLocal`.
   */
  device: {
    files(printerId: string): Promise<StoredFile[]>
    history(printerId: string): Promise<PrintRecord[]>
    issues(printerId: string): Promise<PrinterIssue[]>
    objects(printerId: string): Promise<PrintObject[]>
    /** `plateClear`: the person's answer to the plate question for a step down, with the bed `epoch` it was asked in. */
    jog(printerId: string, axis: 'x' | 'y' | 'z', distanceMm: number, feedMmMin?: number, o?: { plateClear: true; epoch: number }): Promise<void>
    /** `plateClear`: the person's answer to the plate question, for this home only, with the bed `epoch` it was asked in. */
    home(printerId: string, o?: { plateClear: true; epoch: number }): Promise<void>
    skipObject(printerId: string, id: string, epoch: number): Promise<void>
    startFile(printerId: string, path: string, o?: { opts?: StartOptions; bedClear?: boolean; unverifiedOk?: boolean; plateOk?: boolean }): Promise<LocalPrintResult>
  }
  /**
   * Changes to a running print. `apply` needs a token from a card with a `printer.adjust` action
   * whose params are `{printerId, change}`; values outside `limits` are refused with `out_of_range`.
   */
  adjust: {
    limits(printerId: string): Promise<AdjustLimits>
    apply(printerId: string, change: PrintAdjustment, token: ApprovalToken): Promise<void>
    /**
     * Writes a filament slot to the printer (Bambu Lab AMS), with a token from a card whose `printer.adjust` params are
     * `{printerId, slot}`. App connections only, and not while a print runs. Answers the slot as the printer reports it
     * afterwards, and whether that report shows the change yet.
     */
    setSlot(printerId: string, setting: SlotSetting, token: ApprovalToken): Promise<{ slot?: FilamentSlot; shown: boolean }>
    /** Turns the chamber light on or off. App connections only; like the switch on the printer's screen, it asks no approval. */
    light(printerId: string, on: boolean): Promise<void>
  }
  /** The print watch: frames for failure detectors, and their findings. */
  watch: {
    /** Calls `onFrame` with a still of each printing printer every `everyMs` (2000 to 120000, default 10000). */
    subscribe(onFrame: (f: WatchFrame) => void, opts?: { everyMs?: number; printerIds?: string[] }): Promise<() => void>
    /**
     * A detector saw something. Pauses the print only when huginn confirmed it (`confirmed: true`),
     * confidence is at least 0.8 and the person turned on watchAutoPause; otherwise it notifies.
     */
    report(f: { printerId: string; kind: 'spaghetti' | 'first_layer' | 'detached' | 'nozzle_blob' | 'hand' | 'other'; confidence: number; confirmed?: boolean; note?: string; box?: [number, number, number, number] }): Promise<{ paused: boolean }>
    onFinding(cb: (f: { printerId: string; kind: string; confidence: number; confirmed?: boolean; note?: string; at: string }) => void): () => void
    /** The printers huginn double-checks. Detectors read it. */
    huginnPrinters(): Promise<string[]>
    /** App only, audited: whether huginn double-checks findings on this printer. */
    setHuginn(printerId: string, enabled: boolean): Promise<void>
    /** Every printer's bed mask: a polygon in 0 to 1 frame coordinates. Detectors read it. */
    masks(): Promise<Record<string, [number, number][]>>
    /** App only: draw or clear (null) a printer's bed mask. */
    setMask(printerId: string, polygon: [number, number][] | null): Promise<void>
    /** App only: the person answered "this is fine"; detectors get `watch.dismissed`. */
    dismiss(printerId: string, kind: string): Promise<void>
    onDismissed(cb: (d: { printerId: string; kind: string; at: string }) => void): () => void
    /** App only: let the watch pause this printer on a failure (standing permission, off by default). */
    setAutoPause(printerId: string, enabled: boolean): Promise<void>
    /** The camera guard tripped, or a trip was answered (`state: 'clear'`). */
    onGuard(cb: (t: GuardTrip) => void): () => void
    /** The guard's trips and settings, with no frame. App and agent connections. */
    guardState(): Promise<GuardState>
    /** App only: the frame behind a printer's trip, or null. `fresh` takes a new still first. */
    evidence(printerId: string, fresh?: boolean): Promise<{ contentType: string; data: Uint8Array; capturedAt: string } | null>
    /** App only, audited: whether the guard watches this printer (on by default). */
    setGuard(printerId: string, enabled: boolean): Promise<void>
    /** App only: "This plate is clear". Takes a new empty-plate picture now; refused with `busy` while a print is on the plate. */
    plateClear(printerId: string): Promise<{ plateFrom: string }>
    /** App only: checks the plate now. `checked` is false without a detector or a picture. */
    plateCheck(printerId: string): Promise<{ checked: boolean; clear?: boolean }>
    /** App only: "It's fine". Remembers the flagged spot as a plate mark, or, without one, that the camera model alone does not hold this printer. Never keeps the flagged picture. */
    plateIgnore(printerId: string): Promise<{ remembered: 'spot' | 'model' | 'nothing' }>
    /** App only: Check again on a hand card. Takes a new frame and asks the detector whether the hand is still there (`hand: null` without one). */
    handCheck(printerId: string): Promise<{ checked: boolean; hand: boolean | null }>
    /** App only: Resume on the card of a print the guard paused. The click is the approval for that pause; refused with `not_paused` otherwise. */
    resume(printerId: string): Promise<void>
  }
  /** Show and allow the connectors not yet tested on real printers (Duet, Snapmaker, Creality WebSocket, Home Assistant). */
  settings: {
    get(): Promise<HubSettings>
    set(patch: Partial<HubSettings>): Promise<HubSettings>
  }
  /** Register a printer with the bridge. The bridge refuses hosts outside the local network. */
  addPrinter(config: PrinterConfig, info?: Partial<Pick<PrinterInfo, 'vendor' | 'model' | 'nozzleCount' | 'filamentSystem'>>): Promise<PrinterInfo>
  removePrinter(printerId: string): Promise<void>
  /**
   * Scans the local network for printers: Bambu Lab announcements, an mDNS query for Moonraker,
   * OctoPrint and PrusaLink, and Elegoo's UDP broadcast. Only call it when the user starts a scan.
   * `timeoutMs` is 300 to 10000 (default 3000). Hosts off the local network are never returned.
   */
  discover(timeoutMs?: number): Promise<DiscoveredPrinter[]>
  /** Asks one IP address whether a printer is there, without signing in. Empty when nothing answered. */
  probe(host: string, timeoutMs?: number): Promise<DiscoveredPrinter[]>
  /**
   * Tries a printer without registering it or changing anything on it: reach, sign in, read state,
   * read temperatures. The credential must already be in the keychain under `config.credentialRef`.
   * Resolves with the outcome, including failures; it rejects only when the bridge is gone.
   */
  testPrinter(config: PrinterConfig): Promise<PrinterTestResult>
  /**
   * Pairs with a printer that asks for a tap on its own screen (Snapmaker 2.0). Resolves once the
   * user confirmed; the bridge keeps the resulting token in the keychain under the printer's
   * `credentialRef` and never returns it.
   */
  authorizePrinter(printerId: string, timeoutSeconds?: number): Promise<{ stored: boolean }>
  /**
   * App only: a new tunnel address for a printer already reached through a tunnel (`printers.setTunnel`). The bridge
   * checks `host` and stores `credential` (`user:password`) under the printer's `credentialRef`, and keeps the
   * printer's id, name, fleets and jobs. A refused call changes nothing; the reply never carries the credential.
   */
  setPrinterTunnel(printerId: string, host: string, credential: string): Promise<{ printerId: string; host: string; kept?: 'stored' | 'session' }>
  /** Point a service plugin (Spoolman, Home Assistant) at a server on the local network. */
  configureService(pluginId: 'spoolman' | 'home-assistant' | 'bambuddy', baseUrl: string, secretRef?: string): Promise<void>
  /** The configured services: address and whether a keychain secret is named. Never the secret. */
  listServices(): Promise<ServiceEntry[]>
  /** Forgets a service. Resolves false when it was not configured. */
  removeService(pluginId: string): Promise<boolean>
  /** Whether a connected app answers at its address with its key (`services.check`, BamBuddy), and how many printers it lists. */
  checkService(pluginId: 'bambuddy'): Promise<{ ok: true; printers: number }>
  /** Write only. The bridge stores it in the OS keychain and never sends it back. `kept: 'session'` means the
   * keychain refused it and the bridge keeps it in memory until it quits (an older bridge answers nothing). */
  setSecret(name: string, value: string): Promise<SecretKept | void>
  hasSecret(name: string): Promise<boolean>
  deleteSecret(name: string): Promise<void>
  /** Send a G-code line (needs a `gcode` approval token). */
  sendGcode(printerId: string, line: string, token: ApprovalToken): Promise<void>
  /** The key the hub gave when `remember` was asked. Store it where this client keeps credentials; it is shown once. */
  clientKey?: string
  /** The hub's verified public key. Pin it after a first pairing and pass it as `hubKey` next time. */
  hubKey?: string
  /** True when this client paired with a partner app key: it reads and asks, and a person approves every card it raises. */
  partner?: boolean
  /**
   * Runs once when this connection ends, for any reason: `requested` is true after `close()`, false when the socket
   * dropped (the hub stopped, the page was suspended, the network went away). Returns an unsubscribe function.
   */
  onDisconnect(cb: (info: { requested: boolean }) => void): () => void
  close(): void
}

/** A service plugin the hub is pointed at (`services.list`). */
export interface ServiceEntry {
  pluginId: string
  baseUrl: string
  hasSecret: boolean
}

/** sx-link's address on this computer when nothing names another: its default port on 127.0.0.1. */
export const DEFAULT_HUB_URL = 'ws://127.0.0.1:47615'

/**
 * The hub address a tool on this computer uses when it is given none: the loopback port a test or dev run names in
 * `SX_TEST_HUB_PORT` (a whole number from 1024 to 65535), else {@link DEFAULT_HUB_URL}. The desktop app's test and dev
 * builds, sx-link and sx-watch read the same variable, so one setting moves the hub and every client together. Pass
 * the environment explicitly (`process.env` in Node); a browser has none and keeps the default.
 */
export function hubUrlFromEnv(env: Readonly<Record<string, string | undefined>> | undefined): string {
  const raw = env?.['SX_TEST_HUB_PORT']?.trim() ?? ''
  const port = /^\d+$/.test(raw) ? Number(raw) : NaN
  return Number.isInteger(port) && port >= 1024 && port <= 65535 ? `ws://127.0.0.1:${port}` : DEFAULT_HUB_URL
}

export interface ConnectOptions {
  /** Default {@link DEFAULT_HUB_URL}. */
  url?: string
  /**
   * The app code `sx-link` printed (`sx-link code`), or for the MCP server and other tools the agent
   * code (`sx-link code --agent`, or the hub's `agent-code` file). The code decides what this client may do.
   */
  code?: string
  /** Ask for a narrower role than the code gives: `agent` (MCP, tools) or `watch` (a failure detector). */
  role?: 'agent' | 'watch'
  /**
   * The hub's public key (base64 Ed25519): from `hub-key.pub` in its state directory, from the
   * desktop app, or pinned at the first pairing (`host.hubKey`). When set, the client checks the
   * hub's signed `hello` first and sends no code or key to a hub that fails.
   */
  hubKey?: string
  /** A key from an earlier `remember` pairing, used instead of the code. Needs `hubKey`: the key goes only to a hub that proves it. */
  clientKey?: string
  /** Ask the hub for a key so this client can reconnect after a restart without the code. Read it from `host.clientKey`. */
  remember?: { name: string }
  /**
   * A stable id for this app install (letters, digits, `-` and `_`, at most 64). The hub tags the
   * phones this app pairs with it, so a second app on the same hub never removes them in a sync.
   */
  appId?: string
  /** Defaults to the global WebSocket (browsers and Node 22+). */
  WebSocket?: typeof WebSocket
}

interface Pending { resolve(v: unknown): void; reject(e: LinkError): void }
type Listener = (e: PrinterEvent) => void

/** Opens the socket and pairs. Rejects with `LinkError('unauthorized')` for a wrong code. */
export async function connectLink(opts: ConnectOptions): Promise<LinkHost> {
  // A saved key is sent as it is, and it works again on the real hub, so it goes only to a hub that
  // proved the pinned key. Without a pin any program on the port could sign its own hello and keep it.
  if (opts.clientKey && !opts.code && !opts.hubKey) throw new LinkError('hub_identity', 'A saved client key is sent only to a hub whose key is pinned (hubKey). Nothing was sent.')
  const WS = opts.WebSocket ?? globalThis.WebSocket
  const ws = new WS(opts.url ?? DEFAULT_HUB_URL)
  await new Promise<void>((resolve, reject) => {
    ws.addEventListener('open', () => resolve(), { once: true })
    ws.addEventListener('error', () => reject(new LinkError('unreachable', 'Cannot reach sx-link. Is it running?')), { once: true })
    // A socket closed before it opened, with no error first (a proxy that drops it), is unreachable too, not a wait forever.
    ws.addEventListener('close', () => reject(new LinkError('unreachable', 'Cannot reach sx-link. Is it running?')), { once: true })
  })

  let nextId = 1
  const pending = new Map<number, Pending>()
  const listeners = new Map<number, Listener>()
  const inboxListeners = new Set<(d: InboxDelivery) => void>()
  const frameListeners = new Set<(conn: string, frame: string) => void>()
  const closedListeners = new Set<(conn: string) => void>()
  const disconnectListeners = new Set<(info: { requested: boolean }) => void>()
  let requestedClose = false
  let disconnected = false
  const bedListeners = new Set<(b: BedInfo) => void>()
  const queueListeners = new Set<(i: QueueItem | { id: string; removed: true }) => void>()
  const watchFrameListeners = new Set<(d: Record<string, unknown>) => void>()
  const approvalDoneListeners = new Set<(d: ApprovalDone) => void>()
  const dismissedListeners = new Set<(d: { printerId: string; kind: string; at: string }) => void>()
  const quotaListeners = new Set<(q: RemoteQuota) => void>()
  const routeDataListeners = new Set<(routeId: string, data: Uint8Array) => void>()
  const routeClosedListeners = new Set<(routeId: string, reason: PartnerRouteClosedReason) => void>()
  const routeChangedListeners = new Set<(c: { routeId: string; app: string; state: 'open' | 'closed' }) => void>()
  const revokedListeners = new Set<(pairingId: string) => void>()
  const linkCallListeners = new Set<(c: AppLinkCall) => void>()
  const linkAskListeners = new Set<(a: AppLinkAsk) => void>()
  const linkAskEndedListeners = new Set<(askId: number) => void>()
  const linkPhoneAnswerListeners = new Set<(a: AppLinkPhoneAnswer) => void>()
  const findingListeners = new Set<(f: { printerId: string; kind: string; confidence: number; note?: string; at: string }) => void>()
  const guardListeners = new Set<(t: GuardTrip) => void>()
  const alertListeners = new Set<(a: HubAlert) => void>()
  const requestListeners = new Set<(r: ApprovalRequest) => void>()
  const resolvedListeners = new Set<(r: ApprovalResolved) => void>()
  ws.binaryType = 'arraybuffer'
  interface StreamSink { frame: Set<(f: CameraFrame) => void>; stats: Set<(s: CameraStats) => void>; ended: Set<() => void>; status: Set<(s: CameraStatus) => void>; last?: CameraStatus; early: CameraFrame[] }
  const sinks = new Map<number, StreamSink>()
  const sink = (id: number): StreamSink => {
    let k = sinks.get(id)
    if (!k) sinks.set(id, (k = { frame: new Set(), stats: new Set(), ended: new Set(), status: new Set(), early: [] }))
    return k
  }

  ws.addEventListener('message', (m) => {
    if (typeof m.data !== 'string') {
      // A camera frame: 16 byte header, then the payload (see packages/connect/link/src/camera.rs).
      if (!(m.data instanceof ArrayBuffer) || m.data.byteLength < 16) return
      const dv = new DataView(m.data)
      if (dv.getUint8(0) !== 0xc1) return
      const frame: CameraFrame = {
        kind: dv.getUint8(1) === 2 ? 'h264' : 'jpeg',
        key: (dv.getUint8(2) & 1) === 1,
        stream: dv.getUint32(4),
        capturedAt: Number(dv.getBigUint64(8)),
        data: new Uint8Array(m.data, 16),
      }
      const k = sink(frame.stream)
      if (k.frame.size === 0) {
        // Frames can beat the caller to onFrame by a tick; keep a few.
        if (k.early.length < 8) k.early.push(frame)
      } else for (const cb of k.frame) cb(frame)
      return
    }
    const msg = JSON.parse(m.data) as { id?: number; result?: unknown; error?: { code: LinkErrorCode; message: string; details?: Record<string, unknown> }; event?: string; subscription?: number; data?: PrinterEvent }
    if (msg.event === 'pair' || msg.event === 'pair.closed') {
      const p = msg as unknown as { conn: string; frame?: string }
      if (msg.event === 'pair' && typeof p.frame === 'string') for (const cb of frameListeners) cb(p.conn, p.frame)
      if (msg.event === 'pair.closed') for (const cb of closedListeners) cb(p.conn)
      return
    }
    if (msg.event === 'camera.status') {
      const c = msg as unknown as CameraStatus & { stream: number }
      const k = sink(c.stream)
      k.last = { state: c.state, ...(c.attempt !== undefined ? { attempt: c.attempt } : {}), ...(c.retryInMs !== undefined ? { retryInMs: c.retryInMs } : {}), ...(c.reason ? { reason: c.reason } : {}), ...(c.busy ? { busy: true } : {}) }
      for (const cb of k.status) cb(k.last)
      return
    }
    if (msg.event === 'camera.stats' || msg.event === 'camera.ended') {
      const c = msg as unknown as CameraStats & { stream: number }
      const k = sink(c.stream)
      if (msg.event === 'camera.stats') for (const cb of k.stats) cb({ fps: c.fps, kbps: c.kbps, dropped: c.dropped, quality: c.quality })
      else for (const cb of k.ended) cb()
      return
    }
    if ((msg.event === 'bed' || msg.event === 'queue' || msg.event === 'alert' || msg.event === 'approval') && msg.data) {
      const d = msg.data as unknown
      if (msg.event === 'bed') for (const cb of bedListeners) cb(d as BedInfo)
      else if (msg.event === 'queue') for (const cb of queueListeners) cb(d as QueueItem)
      else if (msg.event === 'alert') for (const cb of alertListeners) cb(d as HubAlert)
      else for (const cb of requestListeners) cb(d as ApprovalRequest)
      return
    }
    if (msg.event === 'approval.done' && msg.data) {
      for (const cb of approvalDoneListeners) cb(msg.data as unknown as ApprovalDone)
      return
    }
    if (msg.event === 'approval.resolved' && msg.data) {
      for (const cb of resolvedListeners) cb(msg.data as unknown as ApprovalResolved)
      return
    }
    if (msg.event === 'watch.frame' && msg.data) {
      for (const cb of watchFrameListeners) cb(msg.data as Record<string, unknown>)
      return
    }
    if ((msg.event === 'partnerRoute.data' || msg.event === 'partnerRoute.closed') && msg.data) {
      const d = msg.data as { routeId?: unknown; data?: unknown; reason?: unknown }
      if (typeof d.routeId !== 'string') return
      if (msg.event === 'partnerRoute.data' && typeof d.data === 'string') {
        const bytes = base64ToBytes(d.data)
        for (const cb of routeDataListeners) cb(d.routeId, bytes)
      } else if (msg.event === 'partnerRoute.closed') {
        for (const cb of routeClosedListeners) cb(d.routeId, d.reason as PartnerRouteClosedReason)
      }
      return
    }
    if (msg.event === 'partnerRoute.changed' && msg.data) {
      for (const cb of routeChangedListeners) cb(msg.data as unknown as { routeId: string; app: string; state: 'open' | 'closed' })
      return
    }
    if (msg.event === 'remote.quota' && msg.data) {
      for (const cb of quotaListeners) cb(msg.data as unknown as RemoteQuota)
    }
    if (msg.event === 'appLink.call' && msg.data) {
      for (const cb of linkCallListeners) cb(msg.data as unknown as AppLinkCall)
      return
    }
    if (msg.event === 'appLink.ask' && msg.data) {
      for (const cb of linkAskListeners) cb(msg.data as unknown as AppLinkAsk)
      return
    }
    if (msg.event === 'appLink.phoneAnswer' && msg.data) {
      for (const cb of linkPhoneAnswerListeners) cb(msg.data as unknown as AppLinkPhoneAnswer)
      return
    }
    if (msg.event === 'appLink.askEnded' && msg.data) {
      const id = (msg.data as { askId?: unknown }).askId
      if (typeof id === 'number') for (const cb of linkAskEndedListeners) cb(id)
      return
    }
    if (msg.event === 'remote.pairing.revoked') {
      const id = (msg.data as unknown as { pairingId?: unknown } | undefined)?.pairingId
      if (typeof id === 'string') for (const cb of revokedListeners) cb(id)
    }
    if (msg.event === 'watch.dismissed' && msg.data) {
      for (const cb of dismissedListeners) cb(msg.data as unknown as { printerId: string; kind: string; at: string })
      return
    }
    if (msg.event === 'watch.guard' && msg.data) {
      for (const cb of guardListeners) cb(msg.data as unknown as GuardTrip)
      return
    }
    if (msg.event === 'watch.finding' && msg.data) {
      for (const cb of findingListeners) cb(msg.data as unknown as { printerId: string; kind: string; confidence: number; note?: string; at: string })
      return
    }
    if (msg.event === 'inbox' && msg.data) {
      for (const cb of inboxListeners) cb(msg.data as unknown as InboxDelivery)
      return
    }
    if (msg.event === 'printer' && typeof msg.subscription === 'number' && msg.data) {
      listeners.get(msg.subscription)?.(msg.data)
      return
    }
    if (typeof msg.id !== 'number') return
    const p = pending.get(msg.id)
    if (!p) return
    pending.delete(msg.id)
    if (msg.error) p.reject(new LinkError(msg.error.code, msg.error.message, undefined, msg.error.details))
    else p.resolve(msg.result)
  })
  ws.addEventListener('close', () => {
    const err = new LinkError('closed', 'The sx-link connection closed')
    for (const p of pending.values()) p.reject(err)
    pending.clear()
    disconnected = true
    for (const cb of [...disconnectListeners]) cb({ requested: requestedClose })
    disconnectListeners.clear()
  })

  const call = <T>(method: string, params: Record<string, unknown> = {}): Promise<T> =>
    new Promise<T>((resolve, reject) => {
      if (ws.readyState !== WS.OPEN) return reject(new LinkError('closed', 'The sx-link connection is closed'))
      const id = nextId++
      pending.set(id, { resolve: resolve as (v: unknown) => void, reject })
      ws.send(JSON.stringify({ id, method, params }))
    })

  // Who answers on this port? With a pinned key, nothing secret goes out until the hub proves it.
  const url = new URL(opts.url ?? DEFAULT_HUB_URL)
  const port = Number(url.port || (url.protocol === 'wss:' ? 443 : 80))
  let hello: HubHello
  try {
    hello = await checkHub(call, port, opts.hubKey)
  } catch (e) {
    ws.close()
    throw e
  }
  const hubKey = hello.hubKey

  let clientKey: string | undefined
  let partner = false
  try {
    const extra = { ...(opts.role ? { role: opts.role } : {}), ...(opts.remember ? { remember: true, name: opts.remember.name } : {}) }
    // After a verified hello the code is used only in the code exchange bound to this hello: it never
    // goes on the socket, and a program posing as the hub gets one guess, nothing to test offline.
    const r =
      opts.clientKey && !opts.code
        ? await call<{ paired: boolean; clientKey?: string; partner?: boolean }>('pair', { clientKey: opts.clientKey, ...(opts.role ? { role: opts.role } : {}) })
        : await pairWithCode(call, hello, opts.code ?? '', extra)
    clientKey = r.clientKey
    partner = (r as { partner?: boolean }).partner === true
  } catch (e) {
    ws.close()
    throw e
  }

  const camera: LinkCamera = {
    discover: async (timeoutMs) => (await call<{ cameras: DiscoveredCamera[] }>('cameras.discover', timeoutMs === undefined ? {} : { timeoutMs })).cameras,
    async open(printerId, o = {}) {
      const r = await call<{ stream: number; quality: CameraHandle['quality'] }>('camera.open', { printerId, ...(o.quality ? { quality: o.quality } : {}), ...(o.jpegOnly ? { jpegOnly: true } : {}) })
      const k = sink(r.stream)
      const handle: CameraHandle = {
        stream: r.stream,
        quality: r.quality,
        onFrame(cb) {
          k.frame.add(cb)
          for (const f of k.early.splice(0)) cb(f)
          return () => void k.frame.delete(cb)
        },
        onStats(cb) {
          k.stats.add(cb)
          return () => void k.stats.delete(cb)
        },
        onEnded(cb) {
          k.ended.add(cb)
          return () => void k.ended.delete(cb)
        },
        onStatus(cb) {
          k.status.add(cb)
          if (k.last) cb(k.last)
          return () => void k.status.delete(cb)
        },
        setQuality: async (q) => void (await call('camera.quality', { stream: r.stream, quality: q })),
        async close(reason) {
          sinks.delete(r.stream)
          await call('camera.close', { stream: r.stream, ...(reason ? { reason } : {}) }).catch(() => undefined)
        },
      }
      return handle
    },
    probe: (printerId, windowMs) => call<CameraProbe>('camera.probe', { printerId, ...(windowMs ? { windowMs } : {}) }),
    async grab(printerId) {
      const r = await call<{ contentType: string; dataBase64: string; capturedAt: string; source: 'snapshot' | 'stream' } | null>('camera.grab', { printerId })
      return r ? { contentType: r.contentType, data: base64ToBytes(r.dataBase64), capturedAt: r.capturedAt, source: r.source } : null
    },
    webrtc: async (printerId, sdp) => (await call<{ sdp: string }>('camera.webrtc', { printerId, sdp })).sdp,
  }

  const host: LinkHost = {
    camera,
    plugins: () => call<PluginManifest[]>('plugins'),
    list: () => call<PrinterInfo[]>('list'),
    fleets: () => call<Fleet[]>('fleets.list'),
    createFleet: (name, opts?: FleetOptions) => call<Fleet>('fleets.create', { name, ...opts }),
    renameFleet: (fleetId, name) => call<Fleet>('fleets.rename', { fleetId, name }),
    updateFleet: (fleetId, patch) => call<Fleet>('fleets.update', { fleetId, ...patch }),
    deleteFleet: async (fleetId) => void (await call('fleets.delete', { fleetId })),
    addToFleet: (fleetId, printerId) => call<Fleet>('fleets.add', { fleetId, printerId }),
    removeFromFleet: (fleetId, printerId) => call<Fleet>('fleets.remove', { fleetId, printerId }),
    status: (printerId) => call<PrinterStatus>('status', { printerId }),

    subscribe(printerId, onEvent) {
      let sub: number | undefined
      let stopped = false
      call<{ subscription: number }>('subscribe', { printerId }).then(
        (r) => {
          if (stopped) {
            void call('unsubscribe', { subscription: r.subscription }).catch(() => undefined)
            return
          }
          sub = r.subscription
          listeners.set(sub, onEvent)
        },
        (e: LinkError) => onEvent({ type: 'error', printerId, code: e.code, message: e.message }),
      )
      return () => {
        stopped = true
        if (sub !== undefined) {
          listeners.delete(sub)
          void call('unsubscribe', { subscription: sub }).catch(() => undefined)
        }
      }
    },

    planToolheads: (printerId, needs, selected = {}) => call<ToolheadPlan>('planToolheads', { printerId, needs, selected }),
    prepareToolheads: async (printerId, file, needs, selected) => {
      const r = await call<{ file: { name: string; kind: JobFile['kind']; sha256: string; dataBase64: string }; plan: ToolheadPlan }>('prepareToolheads', { printerId, file: encodeFile(file), needs, selected })
      const bytes = base64ToBytes(r.file.dataBase64)
      return { file: { name: r.file.name, kind: r.file.kind, sha256: r.file.sha256, data: bytes.buffer }, plan: r.plan }
    },
    prepareUpload: async (printerId, file) => {
      const r = await call<{ name: string; kind: JobFile['kind']; sha256: string; dataBase64: string }>('prepareUpload', { printerId, file: encodeFile(file) })
      const bytes = base64ToBytes(r.dataBase64)
      return { name: r.name, kind: r.kind, sha256: r.sha256, data: bytes.buffer }
    },
    upload: (printerId, file, token) => call<RemoteFile>('upload', { printerId, token, file: encodeFile(file) }),
    start: async (file, opts2: StartOptions, token) => void (await call('start', { file, opts: opts2, token })),
    pause: async (printerId, token) => void (await call('pause', { printerId, token })),
    resume: async (printerId, token) => void (await call('resume', { printerId, token })),
    cancel: async (printerId, token) => void (await call('cancel', { printerId, token })),

    async snapshot(printerId) {
      const r = await call<{ contentType: string; dataBase64: string } | null>('snapshot', { printerId })
      return r ? new Blob([base64ToBytes(r.dataBase64)], { type: r.contentType }) : null
    },

    tunnel: (printerId) => call<TunnelReport>('printers.tunnel', { printerId }),

    callTool: (pluginId, tool, input, token) => call('callTool', { pluginId, tool, input, ...(token ? { token } : {}) }),

    addPrinter: (config, info) => call<PrinterInfo>('printers.add', { config, ...(info ? { info } : {}) }),
    removePrinter: async (printerId) => void (await call('printers.remove', { printerId })),
    testPrinter: (config) => call<PrinterTestResult>('printers.test', { config }),
    discover: async (timeoutMs) => (await call<{ printers: DiscoveredPrinter[] }>('discover', timeoutMs === undefined ? {} : { timeoutMs })).printers,
    probe: async (host, timeoutMs) => (await call<{ printers: DiscoveredPrinter[] }>('probe', timeoutMs === undefined ? { host } : { host, timeoutMs })).printers,
    setPrinterTunnel: (printerId, host, credential) => call<{ printerId: string; host: string; kept?: 'stored' | 'session' }>('printers.setTunnel', { printerId, host, credential }),

    authorizePrinter: (printerId, timeoutSeconds) => call<{ stored: boolean }>('printers.authorize', { printerId, ...(timeoutSeconds ? { timeoutSeconds } : {}) }),
    configureService: async (pluginId, baseUrl, secretRef) => void (await call('services.configure', { pluginId, baseUrl, ...(secretRef ? { secretRef } : {}) })),
    listServices: () => call<ServiceEntry[]>('services.list'),
    removeService: async (pluginId) => (await call<{ removed: boolean }>('services.remove', { pluginId })).removed,
    checkService: (pluginId) => call<{ ok: true; printers: number }>('services.check', { pluginId }),
    setSecret: async (name, value) => ({ kept: (await call<{ kept?: string }>('secrets.set', { name, value })).kept === 'session' ? 'session' : 'stored' }),
    hasSecret: async (name) => (await call<{ has: boolean }>('secrets.has', { name })).has,
    deleteSecret: async (name) => void (await call('secrets.delete', { name })),
    sendGcode: async (printerId, line, token) => void (await call('gcode', { printerId, line, token })),
    pair: {
      listen: (enabled, port) => call('pair.listen', { enabled, ...(port === undefined ? {} : { port }) }),
      send: async (conn, frame) => void (await call('pair.send', { conn, frame })),
      close: async (conn) => void (await call('pair.close', { conn })),
      onFrame: (cb) => {
        frameListeners.add(cb)
        return () => void frameListeners.delete(cb)
      },
      onClosed: (cb) => {
        closedListeners.add(cb)
        return () => void closedListeners.delete(cb)
      },
    },
    inbox: {
      list: () => call<InboxDelivery[]>('inbox.list'),
      decline: async (deliveryId) => void (await call('inbox.decline', { deliveryId })),
      onDelivery: (cb) => {
        inboxListeners.add(cb)
        return () => void inboxListeners.delete(cb)
      },
      uploadDelivery: (printerId, deliveryId, token) => call<RemoteFile>('upload', { printerId, deliveryId, token }),
    },
    approvals: {
      register: async (req: ApprovalRequest) => void (await call('approvals.register', { request: req })),
      grant: (requestId) => call<ApprovalToken>('approvals.grant', { requestId }),
      grantWith: (requestId, o) => call<ApprovalToken | { queued: true; itemId: string; notBefore: string; approvedUntil: string }>('approvals.grant', { requestId, bedClear: o.bedClear }),
      deny: async (requestId) => void (await call('approvals.deny', { requestId })),
      pending: () => call<ApprovalRequest[]>('approvals.pending'),
      onRequest: (cb) => {
        requestListeners.add(cb)
        return () => void requestListeners.delete(cb)
      },
      onResolved: (cb) => {
        resolvedListeners.add(cb)
        return () => void resolvedListeners.delete(cb)
      },
      registerWork: (req, work) =>
        call<{ registered: true; answeredIn: 'app' | 'here' }>('approvals.register', { request: req, work: work.kind === 'print' ? { ...work, file: encodeFile(work.file) } : work }),
    },
    onApprovalDone: (cb) => {
      approvalDoneListeners.add(cb)
      return () => void approvalDoneListeners.delete(cb)
    },
    printLocal: (printerId, file, startOptions, bedClear, objects, plateOk) =>
      call<LocalPrintResult>('print.local', { printerId, file: encodeFile(file), ...(startOptions ? { opts: startOptions } : {}), ...(bedClear ? { bedClear: true } : {}), ...(objects?.length ? { objects } : {}), ...(plateOk ? { plateOk: true } : {}) }),
    bed: {
      state: (printerId) => call<BedInfo>('bed.state', { printerId }),
      confirmClear: (printerId) => call<BedInfo>('bed.confirmClear', { printerId }),
      onChange: (cb) => {
        bedListeners.add(cb)
        return () => void bedListeners.delete(cb)
      },
    },
    queue: {
      add: (printerId, file, o = {}) =>
        call<{ item: QueueItem; request?: ApprovalRequest }>('queue.add', { printerId, file: encodeFile(file), ...(o.startOptions ? { opts: o.startOptions } : {}), ...(o.startAfter ? { startAfter: o.startAfter } : {}), ...(o.title ? { title: o.title } : {}) }),
      list: () => call<QueueItem[]>('queue.list'),
      remove: async (id) => void (await call('queue.remove', { id })),
      start: (itemId) => call<{ item: QueueItem; request?: ApprovalRequest }>('queue.start', { itemId }),
      onChange: (cb) => {
        queueListeners.add(cb)
        return () => void queueListeners.delete(cb)
      },
    },
    remoteStart: {
      get: (printerId) => call<RemoteStartState>('remoteStart.get', printerId ? { printerId } : {}),
      set: (printerId, enabled, limits = {}) => call<RemoteStartRow>('remoteStart.set', { printerId, enabled, ...limits }),
    },
    onAlert: (cb) => {
      alertListeners.add(cb)
      return () => void alertListeners.delete(cb)
    },
    appLink: {
      call: (method, args, opts) => call('app.call', { method, args: args ?? {}, ...(opts?.timeoutMs ? { timeoutMs: opts.timeoutMs } : {}) }),
      host: () => call<{ on: boolean; origin?: string | null }>('appLink.host'),
      onCall: (cb) => {
        linkCallListeners.add(cb)
        return () => void linkCallListeners.delete(cb)
      },
      onAsk: (cb) => {
        linkAskListeners.add(cb)
        return () => void linkAskListeners.delete(cb)
      },
      onAskEnded: (cb) => {
        linkAskEndedListeners.add(cb)
        return () => void linkAskEndedListeners.delete(cb)
      },
      reply: async (callId, out) => void (await call('appLink.reply', { callId, ...out })),
      answer: async (askId, decision) => void (await call('appLink.answer', { askId, decision })),
      onPhoneAnswer: (cb) => {
        linkPhoneAnswerListeners.add(cb)
        return () => void linkPhoneAnswerListeners.delete(cb)
      },
      mimirState: async (state) => void (await call('appLink.mimirState', { ...state })),
      grants: () => call<AppLinkGrant[]>('appLink.grants'),
      revoke: async (clientId) => void (await call('appLink.revoke', { clientId })),
    },
    partnerRoutes: {
      list: () => call<PartnerRouteList>('relay.partnerRoute.list'),
      close: (routeId) => call<{ closed: boolean }>('relay.partnerRoute.close', { routeId }),
      open: (app, pairingId) => call('relay.partnerRoute.open', { app, ...(pairingId ? { pairingId } : {}) }),
      send: (routeId, data) => call<{ sent: number }>('relay.partnerRoute.send', { routeId, data: bytesToBase64(data) }),
      onData: (cb) => {
        routeDataListeners.add(cb)
        return () => void routeDataListeners.delete(cb)
      },
      onClosed: (cb) => {
        routeClosedListeners.add(cb)
        return () => void routeClosedListeners.delete(cb)
      },
      onChanged: (cb) => {
        routeChangedListeners.add(cb)
        return () => void routeChangedListeners.delete(cb)
      },
    },
    clients: {
      create: (name, role, opts) => call('clients.create', { name, role, ...(opts?.remote ? { remote: true } : {}), ...(opts?.partner ? { partner: true } : {}) }),
      list: () => call('clients.list'),
      revoke: async (clientId) => void (await call('clients.revoke', { clientId })),
    },
    remote: {
      status: () => call<RemoteStatus>('remote.status'),
      configure: (o) => call<RemoteStatus>('remote.configure', o),
      quota: () => call<RemoteStatus>('remote.quota'),
      setToken: (token) => call<RemoteStatus>('remote.token', { token }),
      onQuota: (cb) => {
        quotaListeners.add(cb)
        return () => void quotaListeners.delete(cb)
      },
      pairings: {
        put: (p) => call('remote.pairings.put', { ...p, ...(opts.appId ? { appId: opts.appId } : {}) }),
        remove: (pairingId) => call('remote.pairings.remove', { pairingId }),
        link: (pairingId, clientId, o) => call('remote.pairings.link', { pairingId, clientId, ...(o?.mismatchOk ? { mismatchOk: true } : {}) }),
        list: () => call('remote.pairings.list'),
        sync: (pairingIds, o) => call('remote.pairings.sync', { pairingIds, ...(o?.removeAll ? { removeAll: true } : {}), ...(opts.appId ? { appId: opts.appId } : {}) }),
      },
      onPairingRevoked: (cb) => {
        revokedListeners.add(cb)
        return () => void revokedListeners.delete(cb)
      },
    },
    push: {
      register: async (reg) => void (await call('push.register', reg)),
      unregister: async (by) => (await call<{ unregistered: number }>('push.unregister', by)).unregistered,
      registerPartner: async (reg) => void (await call('push.registerPartner', reg)),
      partnerApprovals: async (tag, approvals) => void (await call('push.partnerApprovals', { tag, approvals })),
      list: () => call('push.list'),
      status: () => call<PushStatus>('push.status'),
    },
    partners: {
      devices: () => call<PartnerDevices>('partners.devices'),
    },
    device: {
      files: (printerId) => call<StoredFile[]>('files.list', { printerId }),
      history: (printerId) => call<PrintRecord[]>('history.list', { printerId }),
      issues: (printerId) => call<PrinterIssue[]>('issues.list', { printerId }),
      objects: (printerId) => call<PrintObject[]>('objects.list', { printerId }),
      jog: async (printerId, axis, distanceMm, feedMmMin, o) =>
        void (await call('jog', { printerId, axis, distanceMm, ...(feedMmMin ? { feedMmMin } : {}), ...(o?.plateClear ? { plateClear: true, epoch: o.epoch } : {}) })),
      home: async (printerId, o) => void (await call('home', { printerId, ...(o?.plateClear ? { plateClear: true, epoch: o.epoch } : {}) })),
      skipObject: async (printerId, id, epoch) => void (await call('objects.skip', { printerId, id, epoch })),
      startFile: (printerId, path, o = {}) =>
        call<LocalPrintResult>('files.start', { printerId, path, ...(o.opts ? { opts: o.opts } : {}), ...(o.bedClear ? { bedClear: true } : {}), ...(o.unverifiedOk ? { unverifiedOk: true } : {}), ...(o.plateOk ? { plateOk: true } : {}) }),
    },
    adjust: {
      limits: (printerId) => call<AdjustLimits>('adjust.limits', { printerId }),
      apply: async (printerId, change, token) => void (await call('adjust', { printerId, change, token })),
      setSlot: (printerId, setting, token) => call<{ slot?: FilamentSlot; shown: boolean }>('adjust.slot', { printerId, setting, token }),
      light: async (printerId, on) => void (await call('adjust.light', { printerId, on })),
    },
    watch: {
      async subscribe(onFrame, o = {}) {
        const { subscription } = await call<{ subscription: number }>('watch.subscribe', { ...(o.everyMs ? { everyMs: o.everyMs } : {}), ...(o.printerIds ? { printerIds: o.printerIds } : {}) })
        const cb = (d: Record<string, unknown>) => {
          if (d['subscription'] !== subscription) return
          onFrame({
            subscription,
            printerId: String(d['printerId']),
            contentType: String(d['contentType']),
            data: base64ToBytes(String(d['dataBase64'])),
            capturedAt: String(d['capturedAt']),
            source: d['source'] === 'stream' ? 'stream' : 'snapshot',
            ...(typeof d['state'] === 'string' ? { state: d['state'] } : {}),
            ...('layer' in d ? { layer: d['layer'] as number | null } : {}),
            ...('layerCount' in d ? { layerCount: d['layerCount'] as number | null } : {}),
          })
        }
        watchFrameListeners.add(cb)
        return () => {
          watchFrameListeners.delete(cb)
          void call('watch.unsubscribe', { subscription }).catch(() => undefined)
        }
      },
      report: async (f) => ({ paused: (await call<{ paused: boolean }>('watch.report', f)).paused }),
      onFinding: (cb) => {
        findingListeners.add(cb)
        return () => void findingListeners.delete(cb)
      },
      masks: () => call<Record<string, [number, number][]>>('watch.masks'),
      huginnPrinters: () => call<string[]>('watch.huginnPrinters'),
      setHuginn: async (printerId, enabled) => void (await call('watch.huginn', { printerId, enabled })),
      setMask: async (printerId, polygon) => void (await call('watch.mask', { printerId, polygon })),
      dismiss: async (printerId, kind) => void (await call('watch.dismiss', { printerId, kind })),
      onDismissed: (cb) => {
        dismissedListeners.add(cb)
        return () => void dismissedListeners.delete(cb)
      },
      setAutoPause: async (printerId, enabled) => void (await call('watch.autoPause', { printerId, enabled })),
      onGuard: (cb) => {
        guardListeners.add(cb)
        return () => void guardListeners.delete(cb)
      },
      guardState: () => call<GuardState>('watch.guardState'),
      evidence: async (printerId, fresh) => {
        const r = await call<{ contentType: string; dataBase64: string; capturedAt: string } | null>('watch.evidence', { printerId, ...(fresh ? { fresh: true } : {}) })
        return r ? { contentType: r.contentType, data: base64ToBytes(r.dataBase64), capturedAt: r.capturedAt } : null
      },
      setGuard: async (printerId, enabled) => void (await call('watch.guard', { printerId, enabled })),
      plateClear: (printerId) => call<{ plateFrom: string }>('watch.plateClear', { printerId }),
      plateCheck: (printerId) => call<{ checked: boolean; clear?: boolean }>('watch.plateCheck', { printerId }),
      plateIgnore: (printerId) => call<{ remembered: 'spot' | 'model' | 'nothing' }>('watch.plateIgnore', { printerId }),
      handCheck: (printerId) => call<{ checked: boolean; hand: boolean | null }>('watch.handCheck', { printerId }),
      resume: async (printerId) => void (await call('watch.resume', { printerId })),
    },
    settings: {
      get: () => call<HubSettings>('settings.get'),
      set: (patch) => call<HubSettings>('settings.set', patch),
    },
    ...(clientKey ? { clientKey } : {}),
    ...(hubKey ? { hubKey } : {}),
    ...(partner ? { partner } : {}),
    onDisconnect: (cb) => {
      // A connection that already ended answers at once, so a listener added late still hears it.
      if (disconnected) {
        queueMicrotask(() => cb({ requested: requestedClose }))
        return () => undefined
      }
      disconnectListeners.add(cb)
      return () => void disconnectListeners.delete(cb)
    },
    close: () => {
      requestedClose = true
      ws.close()
    },
  }
  return host
}

function encodeFile(f: JobFile): { name: string; kind: JobFile['kind']; sha256: string; dataBase64: string } {
  return { name: f.name, kind: f.kind, sha256: f.sha256, dataBase64: bytesToBase64(new Uint8Array(f.data)) }
}

export function bytesToBase64(bytes: Uint8Array): string {
  let s = ''
  const step = 0x8000
  // `apply` takes the bytes as they are; spreading them walks an iterator, several times slower on a print file.
  for (let i = 0; i < bytes.length; i += step) s += String.fromCharCode.apply(null, bytes.subarray(i, i + step) as unknown as number[])
  return btoa(s)
}

export function base64ToBytes(b64: string): Uint8Array<ArrayBuffer> {
  const s = atob(b64)
  const out = new Uint8Array(s.length)
  for (let i = 0; i < s.length; i++) out[i] = s.charCodeAt(i)
  return out
}

const HELLO_CONTEXT = new TextEncoder().encode('sx-link hello v2\n')
/** A verified hello: the hub's key, the port it signed and the nonces the code exchange is bound to. */
export interface HubHello {
  hubKey: string
  port: number
  clientNonce: Uint8Array
  hubNonce: Uint8Array
}

function concat(...parts: Uint8Array[]): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0))
  let at = 0
  for (const p of parts) {
    out.set(p, at)
    at += p.length
  }
  return out
}

/**
 * Asks the hub to sign a fresh nonce, its own nonce and the port this client reached it on, and
 * checks it. With `pinned`, the signature must come from that key or this throws `hub_identity`
 * before anything secret is sent. A signature for another port means a relay, and fails too.
 * Every hub answers `hello`, so a program that does not is refused even when nothing is pinned:
 * otherwise it could answer with an error and receive the code in clear.
 */
export async function checkHub(call: <T>(method: string, params?: Record<string, unknown>) => Promise<T>, port: number, pinned?: string): Promise<HubHello> {
  const clientNonce = crypto.getRandomValues(new Uint8Array(32))
  let r: { hubKey: string; hubNonce: string; port: number; sig: string }
  try {
    r = await call<{ hubKey: string; hubNonce: string; port: number; sig: string }>('hello', { nonce: bytesToBase64(clientNonce) })
  } catch {
    throw new LinkError('hub_identity', `The program on this port did not prove it is the printer hub for ${productName()}. Nothing was sent.`)
  }
  if (pinned && r.hubKey !== pinned) {
    // Another key. When it signed this very connection, say which, so the person can compare fingerprints.
    let signed = false
    try {
      signed = typeof r.hubKey === 'string' && r.port === port && (await verifyHello(r.hubKey, clientNonce, base64ToBytes(r.hubNonce ?? ''), port, r.sig))
    } catch {
      signed = false
    }
    throw new LinkError('hub_identity', 'The program on this port is not the printer hub you paired with. Nothing was sent.', signed ? r.hubKey : undefined)
  }
  const hubNonce = base64ToBytes(r.hubNonce ?? '')
  if (r.port !== port || !(await verifyHello(r.hubKey, clientNonce, hubNonce, port, r.sig))) {
    throw new LinkError('hub_identity', 'The hub signature did not verify for this connection. Nothing was sent.')
  }
  return { hubKey: r.hubKey, port, clientNonce, hubNonce }
}

/** Checks the hub's Ed25519 signature over the hello transcript. */
export async function verifyHello(hubKey: string, clientNonce: Uint8Array, hubNonce: Uint8Array, port: number, sig: string): Promise<boolean> {
  try {
    const key = await crypto.subtle.importKey('raw', base64ToBytes(hubKey), { name: 'Ed25519' }, false, ['verify'])
    const p = new Uint8Array([(port >> 8) & 0xff, port & 0xff])
    return await crypto.subtle.verify({ name: 'Ed25519' }, key, base64ToBytes(sig), concat(HELLO_CONTEXT, clientNonce, hubNonce, p))
  } catch {
    return false
  }
}

/**
 * Pairs with `code` through the code exchange (CPace, cpace.ts) bound to a verified hello. The hub
 * must prove it holds the same code before this resolves, so a key pinned afterwards is the real
 * hub's, not whatever answered first. A hub that predates the exchange is told apart and named.
 */
export async function pairWithCode<T extends { paired: boolean; clientKey?: string }>(
  call: <R>(method: string, params?: Record<string, unknown>) => Promise<R>,
  hello: HubHello,
  code: string,
  extra: Record<string, unknown> = {},
): Promise<T & { role: string }> {
  const ctx = { hubKey: base64ToBytes(hello.hubKey), port: hello.port, clientNonce: hello.clientNonce, hubNonce: hello.hubNonce }
  const random = crypto.getRandomValues(new Uint8Array(32))
  const run = pakeStart(code, ctx, random)
  random.fill(0)
  try {
    return await runExchange<T>(call, run, extra)
  } finally {
    run.wipe()
  }
}

async function runExchange<T extends { paired: boolean; clientKey?: string }>(
  call: <R>(method: string, params?: Record<string, unknown>) => Promise<R>,
  run: ReturnType<typeof pakeStart>,
  extra: Record<string, unknown>,
): Promise<T & { role: string }> {
  let answer: { pake?: Record<string, string> }
  try {
    answer = await call<{ pake?: Record<string, string> }>('pair', { pake: bytesToBase64(run.ya) })
  } catch (e) {
    // An older hub reads the message as a wrong code. It cannot have learned anything from it.
    if (e instanceof LinkError && e.code === 'unauthorized') throw new LinkError('unauthorized', `This hub is older than this app. Update ${productName()} (sx-link) on the computer to pair.`)
    throw e
  }
  const yb: Record<string, Uint8Array> = {}
  for (const [role, m] of Object.entries(answer.pake ?? {})) if (typeof m === 'string') yb[role] = base64ToBytes(m)
  const tags = run.respond(yb)
  if (!tags) throw new LinkError('hub_identity', 'The hub did not complete the code exchange. Nothing about the code was sent.')
  const confirm = Object.fromEntries(Object.entries(tags).map(([role, t]) => [role, bytesToBase64(t)]))
  const r = await call<T & { role: string; confirm?: string }>('pair', { confirm, ...extra })
  if (typeof r.confirm !== 'string' || !run.hubConfirmed(base64ToBytes(r.confirm))) {
    throw new LinkError('hub_identity', 'The program on this port did not prove it holds the code. Do not trust it.')
  }
  return r
}
