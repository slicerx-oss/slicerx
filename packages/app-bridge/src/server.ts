// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The running-app MCP server: the same tools on macOS, Windows and Linux, each forwarded to the app's agent bridge
// (docs/agent-bridge.md). Reads report what a person would see; acts use the controls and code paths a person's
// clicks, a double-clicked file and the sign-in link use. No tool prints, sends to a printer or deletes anything.
// Errors follow @slicerx/mcp: `Error: <code>: <message>` as text and `{ error: { code, message } }` as structured content.
import { writeFileSync } from 'node:fs'
import { isAbsolute } from 'node:path'
import { McpServer } from '@modelcontextprotocol/sdk/server/mcp.js'
import type { CallToolResult } from '@modelcontextprotocol/sdk/types.js'
import { z } from 'zod'
import { BridgeCallError, type AppClient } from './client.ts'
import { NotRunning } from './connection.ts'

export const SERVER_NAME = 'slicerx-app-bridge'
export const SERVER_VERSION = '0.1.0'
const CHARACTER_LIMIT = 25_000
/** The most filaments a project holds, as the app counts them. */
const MAX_FILAMENTS = 32

function ok(data: unknown): CallToolResult {
  let text = JSON.stringify(data, null, 2) ?? 'null'
  if (text.length > CHARACTER_LIMIT) text = `${text.slice(0, CHARACTER_LIMIT)}\n[truncated at ${CHARACTER_LIMIT} characters; pass since or limit to narrow it]`
  return { content: [{ type: 'text', text }], ...(data && typeof data === 'object' && !Array.isArray(data) ? { structuredContent: data as Record<string, unknown> } : {}) }
}

export function fail(code: string, message: string): CallToolResult {
  return { isError: true, content: [{ type: 'text', text: `Error: ${code}: ${message}` }], structuredContent: { error: { code, message } } }
}

async function guard(fn: () => Promise<CallToolResult>): Promise<CallToolResult> {
  try {
    return await fn()
  } catch (e) {
    if (e instanceof BridgeCallError) return fail(e.code, e.message)
    if (e instanceof NotRunning) return fail('not_running', e.message)
    return fail('internal_error', e instanceof Error ? e.message : String(e))
  }
}

const read = { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false } as const
const act = { readOnlyHint: false, destructiveHint: false, idempotentHint: false, openWorldHint: false } as const

const testid = z.string().min(1).max(120).regex(/^[\w.:-]+$/).describe('The control\'s data-testid, as listed in docs/test-ids.md or by app_testids')
const index = z.number().int().min(0).max(1000).optional().describe('Which match to use when several controls carry the test id (0 is the first on screen)')
const since = z.number().int().min(0).optional().describe('Only entries after this marker (the marker a previous read returned). Default: all kept entries')
const limit = z.number().int().min(1).max(1000).optional().describe('At most this many entries, the newest. Default 200')
const timeoutMs = (def: number, max = 900_000) => z.number().int().min(0).max(max).optional().describe(`How long to wait, in ms. Default ${def}`)

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms))

interface PlateView {
  tab?: string
  marker?: number
  unsavedPrompt?: string | null
  plate?: { loading?: boolean; objects?: { id: string }[] }
}

/** Opens a file through the app and waits until the plate (or the tab, for G-code) changes and loading is done. */
async function openFileAndWait(client: AppClient, path: string, waitMs: number): Promise<unknown> {
  const before = (await client.call('state')) as PlateView
  const ids = (s: PlateView) => (s.plate?.objects ?? []).map((o) => o.id).join('\n')
  const handed = await client.call('open_file', { path })
  const started = Date.now()
  for (;;) {
    await sleep(250)
    const now = (await client.call('state')) as PlateView
    const toasts = (await client.call('toasts', { since: before.marker ?? 0 })) as { entries: { text: string; tone: string }[] }
    const failed = toasts.entries.find((t) => t.tone === 'error')
    if (failed) throw new BridgeCallError('open_failed', failed.text)
    if (now.unsavedPrompt) return { handed, asking: `The app asks whether to save before it ${now.unsavedPrompt}; answer the dialog (app_dialogs, app_click).`, state: now }
    const changed = ids(now) !== ids(before) || now.tab !== before.tab
    if (changed && !now.plate?.loading) return { handed, state: now }
    if (Date.now() - started > waitMs) throw new BridgeCallError('timeout', `The plate did not change within ${waitMs} ms of handing over ${path}.`)
  }
}

/** Registers every tool on a new server that talks to the app through `client`. */
export function createAppBridgeServer(client: AppClient): McpServer {
  const server = new McpServer({ name: SERVER_NAME, version: SERVER_VERSION })
  // `wait` is the tool's default timeoutMs when it is over the 30 s the app and the client give a call that names none.
  const forward = (tool: string, wait?: number) => (args: Record<string, unknown>) => guard(async () => ok(await client.call(tool, wait === undefined ? args : { timeoutMs: wait, ...args })))

  // Reads
  server.registerTool(
    'app_health',
    { title: 'Is the app running', description: 'Whether a bridge build of the app is running and reachable: its name, version, process id, platform, whether its page side is up (pageReady) and the app has started (appReady), the bridge tools it serves, and the keychain service names it keeps credentials under (keychain: its identifier and the names, which never match the installed app\'s).', inputSchema: {}, annotations: read },
    () => guard(async () => ok(await client.health())),
  )
  server.registerTool(
    'app_state',
    {
      title: 'Read the app state',
      description:
        'What the app shows now: the active tab (prepare, preview, feed for the Vault, printers...), the plate (each object with its parts, filament slot, size, Vault listing and the last slice\'s warnings for it), the printer and nozzle, the filament slots, the slicing status with the last slice summary (time, grams, layers, warnings), the print settings panel (settings: the open tab, its sections and whether each is open, change counts, pins, and the objects with their own values), which export commands are on (the mesh exports stay off for a Vault design), whether setup or the save prompt is open, the open sketch (sketch: where it draws, the drawing tool, the mode pill in the view as it reads, such as "Sketching on a face · Line", the drawing as a profile (none, open, invalid or valid), the degrees of freedom left, whether Extrude or Revolve can run and why not, and the drawn loops in plane mm, or null), Slice\'s panes and view switches (panes: the right pane open or shut and whether the person shut it by hand for this project, the playback bar open with its sliders or shut to its transport row, Show toolhead, Show gantry, and the plate toolbar\'s size in px and whether it was dragged), what is selected (selection: the primary object, every selected object, the pick filter with edgeWinsPx when an edge that near the pointer is picked over the face under it, and the picked faces and edges), the active tool (tool: the 3D view\'s tool such as move, rotate or scale, and the object tool open in its panel such as cut or a modeling tool), the panels open (panels: each edge panel open or shut, the windows open such as settings or the command bar, and Model\'s ring menu), where the camera is (camera: orbit center in bed mm, azimuth, elevation, distance, projection and the view preset it is at, or null with no 3D view), the dialogs and toasts on screen, the current log marker, and where the time of the last file open went (lastOpen: milliseconds from the start of the open to the end of each stage, from reading the file to the slice after it), where the time of the last slice went (lastSlice: milliseconds from its start to the end of each stage, from the request to the first frame with its preview, and the time in the engine itself), how long the 3D view took to its first frame (view), and what the geometry engine has answered by operation (geometry, with loadError when a build of the engine did not load, and workers: the geometry workers alive now with the engine memory each holds).',
      inputSchema: {},
      annotations: read,
    },
    forward('state'),
  )
  server.registerTool(
    'app_layers',
    {
      title: 'Read the layer view',
      description:
        'What the layer keys, the layer commands (app.layer_up, app.layer_down, app.layer_one, app.layer_legend) and the jump to a layer field leave in Slice: whether there is a slice to step (showing) and the toolpaths show, the top drawn layer and the layer count, the lowest drawn layer, whether one layer mode is on, whether the legend shows and whether the jump to a layer field is open.',
      inputSchema: {},
      annotations: read,
    },
    forward('layers'),
  )
  server.registerTool(
    'app_spools',
    {
      title: 'Read the loaded spools',
      description:
        'The Filament section of the Slice sidebar: every spool the printer has loaded (or the project holds), each with its slot number and label (A1), material, color, where it comes from (printer, user, model, default), whether a spool is loaded there or the tray is empty, what is left, how many parts on the shown plate print with it (inUse) and their names, and whether it differs from what the printer holds. Also the print profile\'s material, what a click on a spool moves now (target: the selected objects, the plate, or the parts on one filament) and why each object prints on its spool (picks: manual, color, last or material).',
      inputSchema: {},
      annotations: read,
    },
    forward('spools'),
  )
  server.registerTool(
    'app_toasts',
    { title: 'Read toasts', description: 'Toasts the app showed, each with its text, tone (ok, info, warn, error, plain) and time, in order. Pass since to get only newer ones; the answer carries the new marker.', inputSchema: { since, limit }, annotations: read },
    forward('toasts'),
  )
  server.registerTool(
    'app_dialogs',
    { title: 'Read dialogs', description: 'Dialogs that opened and closed, with their titles, test ids and times, and the dialogs open now. Pass since to get only newer events.', inputSchema: { since, limit }, annotations: read },
    forward('dialogs'),
  )
  server.registerTool(
    'app_console',
    {
      title: 'Read the console',
      description: 'Console lines (log, info, warn, error, debug), page errors, unhandled rejections and content security refusals (level csp), with times. Tokens in the text are masked. Pass since to get only newer lines.',
      inputSchema: { since, limit },
      annotations: read,
    },
    forward('console'),
  )
  server.registerTool(
    'app_network',
    {
      title: 'Read backend calls',
      description: 'The app\'s fetch calls and failed resource loads (images, scripts): method, address without its query string, status, ok and time. Never bodies, headers or tokens. Pass since to get only newer calls.',
      inputSchema: { since, limit },
      annotations: read,
    },
    forward('network'),
  )
  server.registerTool(
    'app_user',
    { title: 'Read the signed-in user', description: 'Whether someone is signed in to the Vault, and if so their user id and email. Nothing else about the account.', inputSchema: {}, annotations: read },
    forward('user'),
  )
  server.registerTool(
    'app_screenshot',
    {
      title: 'Screenshot the window',
      description: 'A PNG of the app window\'s content, taken by the web view itself (no screen recording permission needed). Returned as an image; with path, also written to that absolute .png path.',
      inputSchema: { path: z.string().optional().describe('Absolute path ending in .png to also save the image to') },
      annotations: read,
    },
    ({ path }) =>
      guard(async () => {
        const shot = (await client.call('screenshot')) as { data: string; width: number; height: number; bytes: number; mimeType: string }
        if (path !== undefined) {
          if (!isAbsolute(path) || !path.toLowerCase().endsWith('.png')) return fail('invalid_input', 'path must be absolute and end in .png')
          writeFileSync(path, Buffer.from(shot.data, 'base64'))
        }
        const meta = { width: shot.width, height: shot.height, bytes: shot.bytes, ...(path ? { path } : {}) }
        return { content: [{ type: 'image', data: shot.data, mimeType: 'image/png' }, { type: 'text', text: JSON.stringify(meta) }], structuredContent: meta }
      }),
  )
  server.registerTool(
    'app_element',
    { title: 'Read a control', description: 'Every control with this test id: whether it is on screen and enabled, its text, value (never a password), checked, pressed, expanded or current state, and its other data- attributes (data-listing, data-object-id, data-state, data-step), and the pictures in it (address without its query; loaded, pending or failed; on screen or not).', inputSchema: { testid }, annotations: read },
    forward('element'),
  )
  server.registerTool(
    'app_testids',
    { title: 'List test ids', description: 'The test ids on screen now, with how many controls carry each. all: true lists those off screen too.', inputSchema: { all: z.boolean().optional() }, annotations: read },
    forward('testids'),
  )

  // Acts
  server.registerTool(
    'app_click',
    {
      title: 'Click a control',
      description: 'Clicks the control with this test id the way a pointer does. Refuses a control that is off screen or disabled, and any control that prints, sends to a printer or deletes (test ids starting with danger-, the approval dialog, the Print sheet).',
      inputSchema: { testid, index },
      annotations: act,
    },
    forward('click'),
  )
  server.registerTool(
    'app_fill',
    { title: 'Type into a field', description: 'Replaces the value of the input, text area or select with this test id, as typing would (input and change events).', inputSchema: { testid, value: z.string().max(10_000), index }, annotations: act },
    forward('fill'),
  )
  server.registerTool(
    'app_press_key',
    {
      title: 'Press a key',
      description: 'Presses a key (Enter, Escape, Tab, ArrowDown, a, ...) with optional modifiers on the control with this test id, or on whatever has focus. Escape cancels the open dialog and Enter in a form field submits the form, as the browser would.',
      inputSchema: { key: z.string().min(1).max(32), testid: testid.optional(), ctrl: z.boolean().optional(), shift: z.boolean().optional(), alt: z.boolean().optional(), meta: z.boolean().optional() },
      annotations: act,
    },
    forward('press_key'),
  )
  server.registerTool(
    'app_wait_for',
    {
      title: 'Wait for a control',
      description: 'Waits until a control with this test id is visible, hidden, enabled, present or absent (optionally one whose text contains text).',
      inputSchema: { testid, state: z.enum(['visible', 'hidden', 'enabled', 'present', 'absent']).optional(), text: z.string().optional(), timeoutMs: timeoutMs(10_000) },
      annotations: read,
    },
    forward('wait_for'),
  )
  server.registerTool(
    'app_open_file',
    {
      title: 'Open a file',
      description: 'Opens a model or project (STL, 3MF, SX3MF, SXLOCK, OBJ, AMF, STEP, G-code) by absolute path, the way a double-clicked file reaches the app, and waits until it is on the plate. Returns the new state, or says when the app asks to save first.',
      inputSchema: { path: z.string().min(1).describe('Absolute path of the file'), timeoutMs: timeoutMs(60_000) },
      annotations: act,
    },
    ({ path, timeoutMs: wait }) => guard(async () => ok(await openFileAndWait(client, path, wait ?? 60_000))),
  )
  server.registerTool(
    'app_open_vault_design',
    {
      title: 'Open a Vault design',
      description: 'Opens a Vault design by listing id (or slug) or exact title through the Vault: the design\'s sheet, then its Open button, with the download and its progress as a person sees them. Waits until it is on the plate; reports a failed download, a sign-in request or a save prompt instead.',
      inputSchema: { id: z.string().optional(), title: z.string().optional(), timeoutMs: timeoutMs(120_000) },
      annotations: { ...act, openWorldHint: true },
    },
    forward('open_vault_design', 120_000),
  )
  server.registerTool(
    'app_clear_plate',
    { title: 'Clear the plate', description: 'Runs Clear the plate. When the app asks whether to save first, returns that question instead of answering it.', inputSchema: {}, annotations: act },
    forward('clear_plate'),
  )
  server.registerTool(
    'app_move_to_spool',
    {
      title: 'Move to a spool',
      description:
        'Moves an object (or one of its parts), the parts on one filament, or the whole plate to a loaded spool or one of the project\'s mixed filaments, as a click on that spool in the Filament section does. Give object (id or name, with part to move one part), from (the filament whose parts move) or plate: true; with none of them it moves what a click would, and refuses on a plate that prints with two or more filaments. Another material than the profile\'s is allowed: the slice uses that spool\'s settings. Returns how many parts moved and the spools as app_spools reads them.',
      inputSchema: {
        spool: z.union([z.string().min(1).max(40), z.number().int().min(1).max(MAX_FILAMENTS)]).describe('The spool to print with: its label (A3) or slot number, or a mixed filament by its name or number'),
        object: z.string().min(1).max(200).optional().describe('Object id or name on the shown plate'),
        part: z.string().min(1).max(200).optional().describe('One part of that object, by name'),
        from: z.union([z.string().min(1).max(16), z.number().int().min(1).max(MAX_FILAMENTS)]).optional().describe('Move every part that prints with this filament (label or slot number)'),
        plate: z.boolean().optional().describe('Move every part on the shown plate'),
      },
      annotations: { ...act, idempotentHint: true },
    },
    forward('move_to_spool'),
  )
  server.registerTool(
    'app_settings_view',
    {
      title: 'Arrange the print settings',
      description:
        'The print settings panel in Slice (Advanced and Expert modes), as a person arranges it: open a tab (quality, strength, speed, supports, adhesion, multicolor, effects, output; Color only with two or more filaments), open or close sections of that tab by id or name, and pin or unpin settings by key or name (pinned settings show above the tabs). Nothing here changes a setting\'s value. Returns the panel as app_state reads it under settings: the tab, each section with whether it is open and its changed keys, each tab\'s change count, the pins, the objects that print a setting with their own value, and featureFilaments: the Color tab\'s table of which filament prints each feature (outer and inner wall, sparse and solid infill, top and bottom surface, support, support interface) for the scope Print settings edits (the plate, or the selected objects), with each row\'s setting key, its value (0 is the object\'s own filament, null when the selection differs), where the value comes from (plate, own, mixed) and, after a slice that is still current, the filament slots the feature printed with. In the app a row changes like a person changes it: app_click on slice-feature-filament-pick (index is the row) then on slice-feature-filament-option (index is the value).',
      inputSchema: {
        tab: z.string().min(1).max(40).optional().describe('The tab to open, by id (quality) or name'),
        open: z.array(z.string().min(1).max(60)).max(20).optional().describe('Sections of the tab to open, by id (walls) or name'),
        close: z.array(z.string().min(1).max(60)).max(20).optional().describe('Sections of the tab to close'),
        pin: z.array(z.string().min(1).max(80)).max(24).optional().describe('Settings to pin, by key (seam_position) or name'),
        unpin: z.array(z.string().min(1).max(80)).max(24).optional().describe('Settings to unpin'),
      },
      annotations: { ...act, idempotentHint: true },
    },
    forward('settings_view'),
  )
  server.registerTool(
    'app_slice',
    {
      title: 'Slice and wait',
      description: 'Runs Slice the plate and waits for the summary: time, grams, layers, tool changes, warnings. A current slice comes back as it is unless force is true; a stale one slices again, and so does one whose G-code an edit since has changed (an object renamed, a layer mark, whether the profile\'s G-code is trusted as shipped). It slices the plate shown when it starts: another plate shown before that slice lands answers not_ready, naming the plate. A slice that lands out of date (edited while it ran, with no slice about to start for it) comes back at once with stale: true. A slice the engine refuses comes back with status: error, its message and any code (such as resume_void). A Slice that ends with nothing sliced, or fails before it slices, answers not_ready with the reason the app gave, never with an earlier slice or error.',
      inputSchema: { force: z.boolean().optional(), timeoutMs: timeoutMs(300_000) },
      annotations: act,
    },
    forward('slice', 300_000),
  )
  server.registerTool(
    'app_export_gcode',
    {
      title: 'Export G-code',
      description: 'Writes the G-code of the slice on screen to a folder only this user can open, and returns its path and size. Refuses a slice that is stale (also after an object is renamed or a layer mark changes) or unsafe to print, as the Export button does. Never sends it anywhere.',
      inputSchema: { name: z.string().max(120).optional().describe('File name; the slice\'s own name by default') },
      annotations: act,
    },
    forward('export_gcode'),
  )
  server.registerTool(
    'app_auth_callback',
    {
      title: 'Hand over a sign-in link',
      description: 'Hands a sign-in callback link (<scheme>://auth/callback?...) to the app through the same path the system deep link takes. Only that kind of link is accepted, and it is never echoed or logged.',
      inputSchema: { url: z.string().min(1) },
      annotations: { ...act, openWorldHint: true },
    },
    forward('auth_callback'),
  )
  server.registerTool(
    'app_fonts',
    {
      title: 'Load the fonts',
      description:
        'Loads every font face the page declares (or only those of the given families) and says how each one ended: loaded, error (refused by the content security policy, or broken) or loading (not done in 15 s), with its family, weight, style and unicode-range. A face with a unicode-range is fetched here even when no text on screen needs it, so a refusal that would otherwise stay silent shows.',
      inputSchema: { families: z.array(z.string()).optional() },
      annotations: read,
    },
    forward('fonts'),
  )
  return server
}

/** The tool names this server registers, in order. */
export const TOOL_NAMES = [
  'app_health',
  'app_state',
  'app_layers',
  'app_spools',
  'app_toasts',
  'app_dialogs',
  'app_console',
  'app_network',
  'app_user',
  'app_screenshot',
  'app_element',
  'app_testids',
  'app_click',
  'app_fill',
  'app_press_key',
  'app_wait_for',
  'app_open_file',
  'app_open_vault_design',
  'app_clear_plate',
  'app_move_to_spool',
  'app_settings_view',
  'app_slice',
  'app_export_gcode',
  'app_auth_callback',
  'app_fonts',
] as const
