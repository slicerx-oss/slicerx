// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// @slicerx/mcp: a Model Context Protocol server for SlicerX. See README.md.
import { appPaintTools } from './app-paint'
import { readFileSync } from 'node:fs'
import { homedir, tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import type { EngineCall } from '@slicerx/cad-history'
import { productName, type PermissionPolicy } from '@slicerx/contracts'
import { createApprovalBroker, loadPartsTable, localDay, normalizePolicy, type ApprovalBroker, type PartsTable, type PilotTool } from '@slicerx/pilot'
import { createGeomCli } from '@slicerx/pilot/node'
import { createActionLog } from './actionlog'
import { DataStore, resolveDataPaths } from './data'
import { createPlanRegistry, type PlanRegistry } from './design-check'
import type { GateDeps } from './gate'
import { loadPolicy } from './policy'
import { createDemoPrinters, createLinkPrinters, createRoutedBroker, type PrinterBackend, type PrinterMode } from './printers'
import { ProfileCatalog } from './profiles'
import { createCombinedPlanner, createKb, createProfileStore, pilotTools, servicePluginTools, toolContext } from './registry'
import { createSlicerxServer, type ServerContext } from './server'
import { createStubSlicer, type SlicerBackend } from './slicer'
import { createNodeSlicerHost } from './slicerhost'
import { cadTools, wireSketchVia, type SketchVia } from './cad'
import { cloudTools, type CloudOptions } from './cloud'
import { Designs, designFiles, designTools } from './design'
import { paintTools } from './paint'
import { designRenderTools } from './design-render'
import { APP_DESIGN_TOOLS, routeToApp } from './app-route'
import { appSettingsTools } from './app-settings'
import { mimirCloudTools } from './mimir-cloud'
import { mimirTabTools } from './mimir-tab'
import { mimirBrainTools } from './mimir-brain'
import { mimirRunTools } from './mimir-run'
import { appSheetTools } from './app-sheet'
import { appLookTools } from './app-look'
import { appPresetTools } from './app-presets'
import { appExplodeTools } from './app-explode'
import { appUiTools } from './app-ui'
import { appSketchTools } from './app-sketch'
import { appModelPushTools } from './app-model-push'
import { appModelOpPreviewTools } from './app-model-op-preview'
import { appSelectTools } from './app-select'
import { appViewportTools } from './app-viewport'
import { appPreviewMarkerTools } from './app-preview-markers'
import { appPreviewPlaybackTools } from './app-preview-playback'
import { appPreviewGcodeTools } from './app-preview-gcode'
import { appUnitTools } from './app-units'
import { appMixTools } from './app-mixes'
import { appPickFilterTools } from './app-pick-filter'
import { appBrimTools } from './app-brim'
import { appLayerProfileTools } from './app-layer-profile'
import { mimirAskTools } from './mimir-ask'
import { appPartTools } from './app-parts'
import { appVolumeTools } from './app-volumes'
import { appDimensionTools } from './app-dimensions'
import { appPlateTools } from './app-plates'
import { appPreviewTools } from './app-preview'
import { appValueTools } from './app-values'
import { appFeatureFilamentTools } from './app-feature-filaments'
import { appHistoryTools } from './app-history'
import { NO_ENGINE_HOST, designToolset } from './toolset'
import { cadFiles, geomEngine, geomTools, findSxGeom } from './geom'
import { servedGeomEngine, type DesignEngine } from './geom-served'
import { createMcpSetupHost } from './setup'
import { createSxSlicer, findSx } from './sx'
import { sxlockTools, type SxlockOptions } from './sxlock'
import { localTools, type ProjectRef } from './tools'
import { localAiTools, type LocalAiOptions } from './localai'
import { mimirQuotaTools } from './mimir-quota'
import { appAssistantTools } from './app-assistant'
import { mimirMemoryTools } from './mimir-memory'
import { appVaultTools } from './vault-list'

export { createSlicerxServer, SERVER_NAME, SERVER_VERSION, serverTools, type ServerContext } from './server'
export { startHttp, type HttpOptions } from './http'
export { AGENT_CLIENTS, agentKeyRef, installSteps, keychainService, serverEnv, SERVER_ID, SHIPPING_APP_IDENTIFIER, type AgentClient, type AgentClientId, type InstallInput, type InstallStep } from './agents'
export { CLOUD_NOT_CONFIGURED, cloudFromEnv, type CloudOptions } from './cloud'
export { editionAssistantFromEnv, editionColorsFromEnv, editionNameFromEnv } from './edition'
// The app's name in tool text and messages: an app that runs the server in its own process sets its edition's name.
export { productColors, productName, setProductColors, setProductName } from '@slicerx/contracts'
export { assistantBrand, assistantName, setAssistantBrand, setAssistantName } from '@slicerx/contracts'
export { SXLOCK_NOT_CONFIGURED, sxlockFromEnv, type SxlockOptions } from './sxlock'
export { DataStore, resolveDataPaths } from './data'
export { DEFAULT_POLICY_PATH, loadPolicy } from './policy'
export { design3mf, readDesignFile, readDesigns, type Design, type OpenedDesign } from './design'
export { gcode3mf } from './gcode3mf'
export type { SliceSummary } from './slicer'

export type EngineMode = 'auto' | 'sx' | 'stub'

export interface SlicerxMcpOptions {
  dataDir?: string | undefined
  /** The standard parts table slicerx_parts_lookup reads, or the path of its JSON file; default: the bundled table. */
  partsTable?: PartsTable | string | undefined
  /** Directories models may be read from. Undefined: any path the process can read. */
  allowDirs?: string[] | undefined
  outDir?: string | undefined
  engine?: EngineMode | undefined
  sxBin?: string | undefined
  /** Path to sx-geom for the mesh tools (cut, split, repair and so on); default: next to sx, then PATH. */
  sxGeomBin?: string | undefined
  /** The engine designs replay on, instead of sx-geom (embedding and tests); default: sx-geom when found. */
  geomEngine?: EngineCall | undefined
  /** Whether slicerx_design_new makes exact designs when not given `exact` (DesignToolOptions.exactByDefault); default off. */
  exactByDefault?: boolean | undefined
  printers?: PrinterMode | undefined
  /** sx-link WebSocket URL and pairing code, for printers: 'link'. */
  linkUrl?: string | undefined
  linkCode?: string | undefined
  /** sx-link's public key (`hub-key.pub`); the hub must prove it before the code is sent. */
  linkHubKey?: string | undefined
  /** This client's own hub credential (a remembered agent key), instead of the shared agent code. */
  linkClientKey?: string | undefined
  /**
   * With printers through sx-link: run the design tools on the project open in the app while the app link answers
   * (default true; `--no-app` sets false). 'required' (`--app`) runs them only there and refuses while the link does not answer.
   */
  app?: boolean | 'required' | undefined
  /** WebSocket class for the sx-link connection; tests pass a scripted hub. */
  linkWebSocket?: typeof WebSocket | undefined
  /** Permission policy file; defaults to ~/.config/slicerx/mcp-policy.json when present. */
  policyFile?: string | undefined
  /** A policy object instead of a file (embedding and tests). */
  policy?: PermissionPolicy | undefined
  /** Action log (JSONL); defaults to <outDir>/actions.jsonl. */
  logFile?: string | undefined
  /** Where saved profile changes go; defaults to ~/.config/slicerx/profiles. */
  profilesDir?: string | undefined
  allowUrls?: boolean | undefined
  /**
   * Extra tools in the same style from outside the base kit, such as an edition's cloud slicing
   * tools. They go through the same permission gate; the base server never imports them. One with the
   * name of a base tool replaces it, whether or not this machine has the engines the base tool needs.
   */
  extraTools?: PilotTool<never>[] | undefined
  /** The integrator's cloud slicing API. Absent: slicerx_cloud_slice and slicerx_cloud_jobs answer that cloud slicing is not configured. */
  cloud?: CloudOptions | undefined
  /** The edition's account service, for locked projects. Absent: the slicerx_sxlock_open and _export tools answer that it is not configured. */
  sxlock?: SxlockOptions | undefined
  /** Injected clock for tests. */
  now?: (() => number) | undefined
  /** Set up local AI tools (slicerx_local_ai_check, _setup, _status): an edition's switches, or test doubles. */
  localAi?: LocalAiOptions | undefined
  /** The plans slicerx_design_check reads by planId; default a registry of the server's own. */
  plans?: PlanRegistry | undefined
  /** The nozzle diameter in mm slicerx_design_check holds the thinnest wall to, and the smallest hole slicerx_geom_hole makes; default 0.4. */
  nozzleMm?: number | undefined
}

/** Builds the shared context once; each MCP server instance reuses it. */
export async function createContext(opts: SlicerxMcpOptions = {}): Promise<ServerContext> {
  const now = opts.now ?? (() => Date.now())
  const store = new DataStore(resolveDataPaths(opts.dataDir))
  const profiles = new ProfileCatalog(store)
  const outDir = resolve(opts.outDir ?? join(tmpdir(), 'slicerx-mcp'))

  const engine = opts.engine ?? 'auto'
  const sxPath = engine === 'stub' ? undefined : findSx(opts.sxBin)
  let slicer: SlicerBackend | undefined
  let slicerUnavailable: string | undefined
  if (sxPath) slicer = createSxSlicer(sxPath)
  else if (engine === 'sx') slicerUnavailable = `The sx CLI was not found${opts.sxBin ? ` at ${opts.sxBin}` : ' on PATH'}. Build it (docs/install.md) or start the server with --engine stub.`
  else slicer = createStubSlicer()

  const localBroker = createApprovalBroker({ now })
  let broker: ApprovalBroker = localBroker
  const mode = opts.printers ?? 'demo'
  let printers: PrinterBackend | undefined
  if (mode === 'demo') printers = createDemoPrinters(store.paths.demoFleetFile, localBroker, now)
  else if (mode === 'link') {
    if (!opts.linkCode && !opts.linkClientKey) throw new Error('--printers link needs the hub\'s agent code: start sx-link (it writes agent-code in its state directory, see sx-link code --agent), pass --link-state-dir for another directory, or set SLICERX_MCP_LINK_CODE.')
    printers = await createLinkPrinters(opts.linkUrl ?? 'ws://127.0.0.1:47615', opts.linkClientKey ? { clientKey: opts.linkClientKey } : { code: opts.linkCode ?? '' }, opts.linkHubKey, opts.linkWebSocket)
    // Real printers verify tokens from sx-link's broker, so their approvals go through it.
    if (printers.approvals) broker = createRoutedBroker(localBroker, printers.approvals)
  }

  const project: ProjectRef = { current: undefined }
  const nodeSlicer = createNodeSlicerHost(slicer ?? createStubSlicer(), outDir, (config) => project.current?.gcodeIsShipped(config) ?? false, () => project.current?.chosenKeys() ?? new Set())
  const kb = createKb()
  const policy = { allowDirs: opts.allowDirs?.map((d) => resolve(d)), outDir, allowUrls: opts.allowUrls ?? true, samplesDir: store.paths.samplesDir }
  const profileStore = createProfileStore(resolve(opts.profilesDir ?? join(homedir(), '.config', 'slicerx', 'profiles')), localBroker)
  const loaded = opts.policy ? { policy: normalizePolicy(opts.policy), path: undefined } : loadPolicy(opts.policyFile)
  const setup = createMcpSetupHost(printers?.kind === 'link' ? (printers.host as unknown as Parameters<typeof createMcpSetupHost>[0]) : undefined, localBroker)
  const geomBin = findSxGeom(opts.sxGeomBin, sxPath)
  const deps = {
    printers: printers?.host,
    setup,
    slicer: nodeSlicer,
    profiles: profileStore,
    kb,
    project,
    ...(geomBin ? { geom: createGeomCli({ binary: geomBin }) } : {}),
    today: () => localDay(now()),
  }
  const gate: GateDeps = {
    policy: loaded.policy,
    policyPath: loaded.path,
    broker,
    log: createActionLog(resolve(opts.logFile ?? join(outDir, 'actions.jsonl'))),
    pending: new Map(),
    ...(printers?.kind === 'demo'
      ? { annotate: (name: string) => (name.startsWith('printer.') || name === 'diagnose' ? 'These are simulated demo printers, not the user\'s own; real printers appear with --printers link and sx-link running.' : undefined) }
      : {}),
    context: (token, signal, progress) => toolContext(deps, token, signal, progress),
    now,
    waiting: new Map(),
  }
  if (printers?.handOff) {
    gate.handOff = printers.handOff
    const waiting = gate.waiting
    printers.handOff.onDone((d) => waiting?.get(d.requestId)?.(d))
  }
  const parts = typeof opts.partsTable === 'string' ? loadPartsTable(JSON.parse(readFileSync(resolve(opts.partsTable), 'utf8'))) : opts.partsTable
  const registry = [...pilotTools(createCombinedPlanner(kb), parts), ...(await servicePluginTools(printers?.host))]
  // design replays on one served sx-geom for the server, or one process per call when it has no serve mode
  const served = !opts.geomEngine && geomBin ? servedGeomEngine(geomBin, { perCall: geomEngine(geomBin) }) : undefined
  const given = opts.geomEngine as Partial<DesignEngine> | undefined
  const geomCall = opts.geomEngine ?? served
  const keepsBodies = served?.keepsBodies ?? (typeof given?.keepsBodies === 'function' ? given.keepsBodies : undefined)
  const stops = served?.stops ?? (typeof given?.stops === 'function' ? given.stops : undefined)
  const local = localTools({ store, profiles, slicer: nodeSlicer, policy, project, geom: geomCall })
  const designs = geomCall ? new Designs({ engine: geomCall, policy, ...(keepsBodies ? { keepsBodies } : {}), ...(stops ? { stops } : {}) }) : undefined
  const sketchVia: SketchVia = {}
  const appLink = opts.app !== false ? printers?.appLink : undefined
  if (opts.app === 'required' && !appLink) throw new Error('--app needs printers through sx-link (--printers link)')
  // one plan registry for design.check and geom.fit_check, which records the fit checks design.check asks for
  const plans = opts.plans ?? createPlanRegistry()
  const built = geomBin || designs ? [...geomTools({ bin: geomBin, policy, designs, plans, ...(opts.nozzleMm !== undefined ? { nozzleMm: () => opts.nozzleMm } : {}) }), ...cadTools({ files: cadFiles({ bin: geomBin, policy }), designs, plans, sketchVia, ...(opts.nozzleMm !== undefined ? { nozzleMm: () => opts.nozzleMm } : {}) }), ...(designs ? [...designTools(designs, designFiles(policy, designs.deps.engine), { plans, exactByDefault: opts.exactByDefault, ...(opts.nozzleMm !== undefined ? { nozzleMm: () => opts.nozzleMm! } : {}) }), ...paintTools(designs, { filamentColors: () => project.current?.filaments().map((f) => f.color) ?? [] }), ...designRenderTools(designs)] : [])] : []
  // Without an engine here, the design tools still work on the app's project, through the link.
  const here = appLink && !designs ? [...built, ...designToolset(NO_ENGINE_HOST).filter((t) => APP_DESIGN_TOOLS.has(t.name) && !built.some((b) => b.name === t.name))] : built
  // The plate edits go to the app's shown plate too, unless this server's own project has the object.
  const serverHas = (object: string): boolean => project.current?.objects().some((o) => o.id === object || o.name === object) ?? false
  const route = (t: PilotTool<never>[]) => (appLink ? routeToApp(t, appLink, productName(), { required: opts.app === 'required', serverHas, serverProject: () => project.current !== undefined }) : t)
  const geom = route(here)
  wireSketchVia(sketchVia, geom, appLink)
  const cloud = cloudTools({ cloud: opts.cloud, store, profiles, policy })
  const locked = sxlockTools({ sxlock: opts.sxlock, policy })
  const localAi = localAiTools(opts.localAi)
  const mimir = [...appAssistantTools(appLink, productName()), ...mimirQuotaTools(appLink, productName()), ...mimirCloudTools(appLink, productName()), ...mimirTabTools(appLink, productName()), ...mimirMemoryTools(appLink, productName()), ...mimirBrainTools(appLink, productName()), ...mimirRunTools(appLink, productName())]
  // Vault designs as the open app's Vault lists them, read with the app's own store session.
  const vault = appVaultTools(appLink, productName())
  // The app's plates, and showing one of them as its plate picker does; its named values; its feature filament table.
  const plates = [...appPlateTools(appLink, productName()), ...appValueTools(appLink, productName()), ...appFeatureFilamentTools(appLink, productName())]
  // The app's window: workspace, tab, selection, plate shown, printer chosen and panels open, and changing what it shows.
  const ui = appUiTools(appLink, productName())
  const history = appHistoryTools(appLink, productName())
  // View preferences (framing, toolbar size, Model display units and pick filter), live viewport telemetry, the shown
  // plate's brim ears and the slice preview.
  const look = [
    ...appLookTools(appLink, productName()),
    ...appExplodeTools(appLink, productName()),
    ...appUnitTools(appLink, productName()),
    ...appMixTools(appLink, productName()),
    ...appPickFilterTools(appLink, productName()),
    ...appViewportTools(appLink, productName()),
    ...appBrimTools(appLink, productName()),
    ...appLayerProfileTools(appLink, productName()),
    ...appPreviewTools(appLink, productName()),
    ...appPreviewMarkerTools(appLink, productName()),
    ...appPreviewPlaybackTools(appLink, productName()),
    ...appPreviewGcodeTools(appLink, productName()),
  ]
  // The open sketch's dimension boxes, read and set as the person types them on the shape.
  const sketchBoxes = appSketchTools(appLink, productName())
  // Model's Select Other: what is under a spot of the view, and picking one of those things.
  const select = appSelectTools(appLink, productName())
  const volumes = [...appVolumeTools(appLink, productName()), ...appPartTools(appLink, productName()), ...appDimensionTools(appLink, productName())]
  // Push and pull as the person has it open in Model: its face and pending distance, and a distance typed in for them.
  const push = appModelPushTools(appLink, productName())
  // The open Model tool's operation preview: ok or error, its message, and whether the last good one is kept.
  const opPreview = appModelOpPreviewTools(appLink, productName())
  // A client's dimension sheets go to the person through the open app, while the link is in use.
  const sheets = appLink ? appSheetTools(appLink, productName()) : []
  // A message to mimir in the open app, with pictures and PDFs, and the conversation read back.
  const asks = appLink ? mimirAskTools(appLink, productName()) : []
  // The first tool of a name is the one served, so the extra tools go first and replace base tools of the same name.
  // Listed last, they lost to the CAD tools the server adds only when it finds sx-geom, so they worked on some machines.
  const tools = [...(opts.extraTools ?? []), ...registry, ...route(local), ...geom, ...sheets, ...asks, ...plates, ...ui, ...history, ...appPaintTools(appLink, productName()), ...look, ...appSettingsTools(appLink, productName()), ...appPresetTools(appLink, productName()), ...sketchBoxes, ...select, ...push, ...opPreview, ...volumes, ...cloud, ...locked, ...localAi, ...mimir, ...vault].filter((t) => printers || t.source !== 'plugin')

  return {
    store,
    profiles,
    policy,
    slicer,
    ...(slicerUnavailable !== undefined ? { slicerUnavailable } : {}),
    printers,
    tools,
    gate,
  }
}
