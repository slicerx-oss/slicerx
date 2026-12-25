// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The camera client against the real sx-link binary and the camera mocks. The canvas renderer needs a
// browser, so these tests use a recording renderer; avcCodecString is checked on its own.
import assert from 'node:assert/strict'
import { spawn, type ChildProcessByStdio } from 'node:child_process'
import { existsSync, mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import type { Readable } from 'node:stream'
import { after, before, test } from 'node:test'
import { startMocks, type RunningMocks } from '@slicerx/mock-printers'
import { avcCodecString, connectLink, LinkError, linkCameraStreams, type CameraFrame, type LinkHost, type Renderer } from './index.ts'
import { createCanvasRenderer, FIRST_PICTURE_MS } from './camera.ts'

// Runs only when SX_LINK_BIN names a built sx-link (cargo build -p sx-link), with a throwaway state
// directory and file secrets, so a test never touches the real hub state or the keychain.
const bin = process.env['SX_LINK_BIN'] ?? ''
const skip = bin && existsSync(bin) ? false : 'set SX_LINK_BIN to a built sx-link to run'
const dir = skip ? '' : mkdtempSync(join(tmpdir(), 'sx-link-test-'))

let proc: ChildProcessByStdio<null, Readable, Readable>
let mocks: RunningMocks
let host: LinkHost

before(async () => {
  if (skip) return
  mocks = await startMocks({ only: ['moonraker', 'prusalink', 'rtsp-camera'], state: 'idle', camera: false })
  proc = spawn(bin, ['--port', '0', '--state-dir', dir, '--secrets', 'file', '--no-mdns', ...(process.env['SX_TEST_LAN'] === '1' ? [] : ['--loopback'])], { stdio: ['ignore', 'pipe', 'pipe'] })
  let out = ''
  const [url, code] = await new Promise<[string, string]>((resolve, reject) => {
    proc.stdout.on('data', (d: Buffer) => {
      out += d.toString()
      const u = /ws:\/\/127\.0\.0\.1:\d+/.exec(out)
      const c = /pairing code: ([A-Z0-9]{4}-[A-Z0-9]{4})/.exec(out)
      if (u && c) resolve([u[0], c[1] ?? ''])
    })
    proc.once('exit', () => reject(new Error('sx-link exited early')))
  })
  host = await connectLink({ url, code })
  await host.addPrinter({ id: 'voron', name: 'Voron', plugin: 'moonraker', host: '127.0.0.1', port: mocks.ports.moonraker ?? 0 })
  await host.addPrinter({ id: 'mk4', name: 'MK4S', plugin: 'prusalink', host: '127.0.0.1', port: mocks.ports.prusalink ?? 0 })
  // A camera that is not the printer's own. The mock without a login keeps the OS keychain out of the test.
  await host.addPrinter({ id: 'ipcam', name: 'IP camera', plugin: 'moonraker', host: '127.0.0.1', cameraUrl: `rtsp://127.0.0.1:${mocks.ports['rtsp-open'] ?? 0}/live` })
})

after(async () => {
  host?.close()
  proc?.kill()
  if (dir) rmSync(dir, { recursive: true, force: true })
  await mocks?.stop()
})

const until = async (ok: () => boolean, ms = 6000) => {
  for (let t = 0; t < ms && !ok(); t += 25) await new Promise((r) => setTimeout(r, 25))
  assert.ok(ok(), 'timed out')
}

class Recorder implements Renderer {
  frames: CameraFrame[] = []
  closed = false
  media = null
  draw(f: CameraFrame) {
    this.frames.push(f)
  }
  close() {
    this.closed = true
  }
}

test('avcCodecString reads the profile, constraints and level from the SPS', () => {
  assert.equal(avcCodecString(new Uint8Array([0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1f, 0x95, 0xa8])), 'avc1.42001f')
  assert.equal(avcCodecString(new Uint8Array([0, 0, 1, 0x67, 0x64, 0x00, 0x28, 0xac])), 'avc1.640028')
  assert.equal(avcCodecString(new Uint8Array([0, 0, 0, 1, 0x65, 1, 2, 3, 4, 5, 6, 7])), undefined)
  assert.equal(avcCodecString(new Uint8Array()), undefined)
})

test('JPEG frames arrive with their header fields, stats follow, quality changes and close stops it', { skip }, async () => {
  const cam = await host.camera.open('voron', { quality: 'medium' })
  assert.equal(cam.quality, 'medium')
  const frames: CameraFrame[] = []
  const stats: { fps: number; quality: string }[] = []
  cam.onFrame((f) => frames.push(f))
  cam.onStats((s) => stats.push(s))
  await until(() => frames.length >= 3)
  for (const f of frames) {
    assert.equal(f.kind, 'jpeg')
    assert.equal(f.key, true)
    assert.equal(f.stream, cam.stream)
    assert.deepEqual([...f.data.subarray(0, 2)], [0xff, 0xd8])
    assert.ok(Math.abs(Date.now() - f.capturedAt) < 5000)
  }
  await until(() => stats.length > 0)
  assert.ok((stats[0]?.fps ?? 0) > 0)
  await cam.setQuality('low')
  await cam.close()
  await new Promise((r) => setTimeout(r, 300))
  const n = frames.length
  await new Promise((r) => setTimeout(r, 500))
  assert.equal(frames.length, n, 'no frames after close')
})

test('H.264 from an RTSP camera arrives as Annex B with the parameter sets on the first key frame', { skip }, async () => {
  const cam = await host.camera.open('ipcam')
  const frames: CameraFrame[] = []
  cam.onFrame((f) => frames.push(f))
  await until(() => frames.length >= 4)
  assert.equal(frames[0]?.kind, 'h264')
  assert.equal(frames[0]?.key, true)
  assert.equal(avcCodecString(frames[0]?.data ?? new Uint8Array()), 'avc1.42001f')
  await cam.close()
})

test('a printer with no camera rejects with not_supported and an unknown one with not_found', { skip }, async () => {
  await assert.rejects(host.camera.open('mk4'), (e: unknown) => e instanceof LinkError && e.code === 'not_supported')
  await assert.rejects(host.camera.open('nope'), (e: unknown) => e instanceof LinkError && e.code === 'not_found')
})

test('probe reports the source before anything streams', { skip }, async () => {
  const p = await host.camera.probe('voron', 700)
  assert.equal(p.ok, true)
  assert.equal(p.kind, 'jpeg')
  assert.ok(p.fps > 3)
  assert.equal(p.recommended, 'high')
})

test('the player session draws frames, reports stats and follows quality', { skip }, async () => {
  const rec = new Recorder()
  const streams = linkCameraStreams(host, { renderer: () => rec })
  const session = await streams.open({ id: 'voron', name: 'Voron' }, { quality: 'high' })
  assert.equal(session.mode, 'live')
  assert.equal(session.route, 'lan')
  assert.deepEqual([...session.supported], ['low', 'medium', 'high'])
  const stats: { fps: number; latencyMs: number }[] = []
  session.onStats((s) => stats.push(s))
  await until(() => rec.frames.length >= 3 && stats.length > 0)
  assert.ok((stats[0]?.latencyMs ?? -1) >= 0)
  await session.setQuality('low')
  assert.equal(session.quality, 'low')
  session.close()
  assert.equal(rec.closed, true)
})

test('opening can be canceled, and a printer without a camera lets the player fall back', { skip }, async () => {
  const streams = linkCameraStreams(host, { renderer: () => new Recorder() })
  const ctl = new AbortController()
  ctl.abort()
  await assert.rejects(streams.open({ id: 'voron', name: 'Voron' }, { quality: 'high', signal: ctl.signal }), { name: 'AbortError' })
  await assert.rejects(streams.open({ id: 'mk4', name: 'MK4S' }, { quality: 'high' }), (e: unknown) => e instanceof LinkError && e.code === 'not_supported')
})

// A peer that behaves like a browser's for what openWebRtc uses: it gathers, takes the answer, and
// then connects (or fails, when told to) and delivers one video track.
class FakePeer extends EventTarget {
  iceGatheringState = 'complete'
  connectionState = 'new'
  localDescription: { sdp: string } | null = null
  closed = false
  offer = ''
  outcome: 'connect' | 'fail' | 'silent'
  constructor(outcome: 'connect' | 'fail' | 'silent') {
    super()
    this.outcome = outcome
  }
  addTransceiver() {}
  async createOffer() {
    return { type: 'offer', sdp: 'v=0\r\no=- 1 1 IN IP4 0.0.0.0\r\ns=-\r\nt=0 0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:0\r\n' }
  }
  async setLocalDescription(d: { sdp: string }) {
    this.localDescription = d
    this.offer = d.sdp
  }
  async setRemoteDescription(d: { sdp: string }) {
    assert.ok(d.sdp.startsWith('v=0'))
    setTimeout(() => {
      this.connectionState = this.outcome === 'fail' ? 'failed' : 'connected'
      this.dispatchEvent(new Event('connectionstatechange'))
      if (this.outcome === 'connect') {
        const ev = Object.assign(new Event('track'), { streams: [{ id: 'cam' }], track: {} })
        this.dispatchEvent(ev)
      }
    }, 10)
  }
  async getStats() {
    return new Map<string, unknown>([['a', { type: 'inbound-rtp', kind: 'video', framesPerSecond: 15, bytesReceived: 1000 }]])
  }
  close() {
    this.closed = true
  }
}

test('WebRTC: the offer goes through the bridge to the camera service and media comes back on the peer', { skip }, async () => {
  const peer = new FakePeer('connect')
  const streams = linkCameraStreams(host, { renderer: () => new Recorder(), webrtc: { createPeer: () => peer as unknown as RTCPeerConnection } })
  const session = await streams.open({ id: 'voron', name: 'Voron' }, { quality: 'high' })
  assert.deepEqual((session.media as unknown as { id: string }).id, 'cam')
  assert.deepEqual([...session.supported], ['high'])
  assert.equal(session.route, 'lan')
  session.close()
  assert.equal(peer.closed, true)
})

test('WebRTC falls back to bridge frames when the printer has no WebRTC service, or the connection fails', { skip }, async () => {
  // The IP camera is an RTSP camera, not a WebRTC one: signaling is unsupported, frames take over.
  const rec = new Recorder()
  const peer = new FakePeer('connect')
  const streams = linkCameraStreams(host, { renderer: () => rec, webrtc: { createPeer: () => peer as unknown as RTCPeerConnection } })
  const session = await streams.open({ id: 'ipcam', name: 'IP camera' }, { quality: 'high' })
  assert.equal(peer.closed, true, 'the failed WebRTC attempt was closed')
  await until(() => rec.frames.length >= 2)
  assert.equal(rec.frames[0]?.kind, 'h264')
  session.close()

  // ICE fails on a printer that does answer: the peer is closed and frames are used.
  const bad = new FakePeer('fail')
  const rec2 = new Recorder()
  const s2 = await linkCameraStreams(host, { renderer: () => rec2, webrtc: { createPeer: () => bad as unknown as RTCPeerConnection } }).open({ id: 'voron', name: 'Voron' }, { quality: 'high' })
  assert.equal(bad.closed, true)
  await until(() => rec2.frames.length >= 2)
  assert.equal(rec2.frames[0]?.kind, 'jpeg')
  s2.close()
})

test('camera discovery returns well formed ONVIF suggestions', { skip }, async () => {
  // The bridge sends a real multicast probe here, so the answer depends on the network; the shape does not.
  const found = await host.camera.discover(300)
  assert.ok(Array.isArray(found))
  for (const c of found) assert.match(c.cameraUrl, /^onvif:\/\//)
})

// A live view with no picture says why: the renderer's own reason (a codec this machine cannot
// decode), and the camera stopping. No bridge needed: the camera calls are faked.
test('a live view says in one line why there is no picture', async () => {
  let ended: (() => void) | undefined
  let closedWith: string | undefined
  let setStatus: ((s: { state: 'live' | 'retrying' | 'failed'; retryInMs?: number; reason?: string; busy?: boolean }) => void) | undefined
  const handle = {
    stream: 1,
    quality: 'high' as const,
    onFrame: () => () => undefined,
    onStats: () => () => undefined,
    onEnded: (cb: () => void) => {
      ended = cb
      return () => undefined
    },
    onStatus: (cb: (s: { state: 'live' | 'retrying' | 'failed'; retryInMs?: number; reason?: string; busy?: boolean }) => void) => {
      setStatus = cb
      return () => undefined
    },
    setQuality: async () => undefined,
    close: async (reason?: string) => {
      closedWith = reason
    },
  }
  const camera = {
    probe: async () => ({ ok: true, firstFrameMs: 100, fps: 15, kbps: 900, recommended: 'high' as const }),
    open: async () => handle,
  } as unknown as LinkHost['camera']
  let tell: ((text: string) => void) | undefined
  const renderer: Renderer = {
    media: null,
    draw: () => undefined,
    onProblem: (cb) => {
      tell = cb
      return () => undefined
    },
    close: () => undefined,
  }
  const s = await linkCameraStreams({ camera }, { webrtc: false, renderer: () => renderer }).open({ id: 'h2d', name: 'H2D' }, { quality: 'high' })
  const said: string[] = []
  s.onProblem?.((t) => said.push(t))
  tell?.("This computer cannot decode the camera's video (H.264, avc1.640028).")
  tell?.('')
  // The bridge tries a camera that dropped the connection again, and says when it is back.
  const states: string[] = []
  s.onStatus?.((st) => states.push(st.state))
  setStatus?.({ state: 'retrying', retryInMs: 5000 })
  setStatus?.({ state: 'live' })
  // A camera that closed several connections in a row is left alone for a while: busy, not dropped.
  setStatus?.({ state: 'retrying', retryInMs: 30000, reason: 'The camera is busy.', busy: true })
  setStatus?.({ state: 'live' })
  // A camera that will not open by waiting: its reason, and no "stopped" line after it.
  setStatus?.({ state: 'failed', reason: 'The printer refused the camera login. Check the access code.' })
  assert.deepEqual(states, ['live', 'retrying', 'live', 'retrying', 'live', 'failed'])
  ended?.()
  assert.deepEqual(said, [
    "This computer cannot decode the camera's video (H.264, avc1.640028).",
    '',
    'The camera connection dropped. Trying again in 5 s.',
    '',
    'The camera is busy. Trying again in 30 s.',
    '',
    'The printer refused the camera login. Check the access code.',
  ])
  // The reason a view gives for closing reaches the bridge, for its connection log.
  s.close('the view closed or the app navigated away')
  assert.equal(closedWith, 'the view closed or the app navigated away')
})

// The canvas renderer outside a browser: a canvas that keeps nothing and a JPEG decoder that only gives a size.
function fakeCanvas(): () => void {
  const g = globalThis as Record<string, unknown>
  const saved = { document: g['document'], createImageBitmap: g['createImageBitmap'] }
  g['document'] = { createElement: () => ({ width: 0, height: 0, captureStream: () => ({ getTracks: () => [] }), getContext: () => ({ drawImage: () => undefined }) }) }
  g['createImageBitmap'] = async () => ({ width: 1280, height: 720, close: () => undefined })
  return () => {
    g['document'] = saved.document
    g['createImageBitmap'] = saved.createImageBitmap
  }
}
const settle = () => new Promise((resolve) => setImmediate(resolve))
const jpeg = (): CameraFrame => ({ kind: 'jpeg', key: true, stream: 1, capturedAt: Date.now(), data: new Uint8Array([0xff, 0xd8, 0xff, 0xd9]) })

// The first drawn picture is news even when nothing went wrong before it: the live view listens for it to know a
// picture is up.
test('the canvas renderer tells its listeners once that a picture is drawn', async () => {
  const restore = fakeCanvas()
  try {
    const r = createCanvasRenderer()
    const heard: string[] = []
    r.onProblem?.((t) => heard.push(t))
    r.draw(jpeg())
    await settle()
    r.draw(jpeg())
    await settle()
    assert.deepEqual(heard, [''])
    r.close()
  } finally {
    restore()
  }
})

// A camera whose frames are drawn never gets the "no picture" line, however long the view stays open (an A1 mini
// showed it over a moving picture).
test('a live view with a drawn frame does not say there is no picture', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] })
  const restore = fakeCanvas()
  try {
    let frame: ((f: CameraFrame) => void) | undefined
    const handle = {
      stream: 1,
      quality: 'high' as const,
      onFrame: (cb: (f: CameraFrame) => void) => {
        frame = cb
        return () => undefined
      },
      onStats: () => () => undefined,
      onEnded: () => () => undefined,
      onStatus: () => () => undefined,
      setQuality: async () => undefined,
      close: async () => undefined,
    }
    const camera = {
      probe: async () => ({ ok: true, kind: 'jpeg', firstFrameMs: 300, fps: 4, kbps: 600, recommended: 'high' as const }),
      open: async () => handle,
    } as unknown as LinkHost['camera']
    const s = await linkCameraStreams({ camera }, { webrtc: false }).open({ id: 'a1', name: 'A1 mini' }, { quality: 'high' })
    const said: string[] = []
    s.onProblem?.((x) => said.push(x))
    frame?.(jpeg())
    await settle()
    t.mock.timers.tick(FIRST_PICTURE_MS)
    assert.deepEqual(said, [])
    s.close()
  } finally {
    restore()
  }
})

// The Linux web view aborts on a <video>: there the session hands over its canvas, and neither captureStream nor
// WebRTC, which both end in a <video>, is touched.
test('with canvas set, a session gives the drawn canvas and no stream', async () => {
  const restore = fakeCanvas()
  const canvas = { width: 0, height: 0, captureStream: () => assert.fail('captured the canvas'), getContext: () => ({ drawImage: () => undefined }) }
  ;(globalThis as Record<string, unknown>)['document'] = { createElement: () => canvas }
  try {
    let frame: ((f: CameraFrame) => void) | undefined
    const none = () => () => undefined
    const camera = {
      probe: async () => ({ ok: true, kind: 'jpeg', firstFrameMs: 300, fps: 4, kbps: 600, recommended: 'high' as const }),
      open: async () => ({ stream: 1, quality: 'high' as const, onFrame: (cb: (f: CameraFrame) => void) => ((frame = cb), () => undefined), onStats: none, onEnded: none, onStatus: none, setQuality: async () => undefined, close: async () => undefined }),
    } as unknown as LinkHost['camera']
    const s = await linkCameraStreams({ camera }, { canvas: true, webrtc: { createPeer: () => assert.fail('tried WebRTC') } }).open({ id: 'a1', name: 'A1 mini' }, { quality: 'high' })
    assert.equal(s.media, null)
    assert.equal(s.canvas, canvas as unknown as HTMLCanvasElement)
    frame?.(jpeg())
    await settle()
    assert.deepEqual([canvas.width, canvas.height], [1280, 720])
    s.close()
  } finally {
    restore()
  }
})

// The same through the bridge: a camera streaming JPEG frames into the canvas renderer is past the "no picture"
// wait with nothing said.
test('a live view on a streaming camera says nothing once its wait for a first picture is over', { skip }, async () => {
  const restore = fakeCanvas()
  try {
    const s = await linkCameraStreams(host, { webrtc: false }).open({ id: 'voron', name: 'Voron' }, { quality: 'high' })
    const said: string[] = []
    s.onProblem?.((x) => said.push(x))
    let fps = 0
    s.onStats((st) => (fps = st.fps))
    await until(() => fps > 0)
    await new Promise((r) => setTimeout(r, FIRST_PICTURE_MS + 500))
    assert.deepEqual(said, [])
    s.close()
  } finally {
    restore()
  }
})

// A probe that answers busy (another probe or a view has the camera) caps nothing: the stream opens at
// the asked quality. One that looked caps it at its recommendation. No bridge needed.
test('a busy probe leaves the asked quality, a measured one caps it', async () => {
  const opened: string[] = []
  const camera = (probe: Record<string, unknown>) =>
    ({
      probe: async () => probe,
      open: async (_id: string, o: { quality: 'low' | 'medium' | 'high' }) => {
        opened.push(o.quality)
        return { stream: 1, quality: o.quality, onFrame: () => () => undefined, onStats: () => () => undefined, onEnded: () => () => undefined, onStatus: () => () => undefined, setQuality: async () => undefined, close: async () => undefined }
      },
    }) as unknown as LinkHost['camera']
  const renderer = (): Renderer => ({ media: null, draw: () => undefined, close: () => undefined })
  const open = async (probe: Record<string, unknown>) => (await linkCameraStreams({ camera: camera(probe) }, { webrtc: false, renderer }).open({ id: 'p', name: 'P' }, { quality: 'high' })).close()
  for (const busyWith of ['probe', 'stream', 'held']) await open({ ok: false, busy: true, busyWith, kind: null, firstFrameMs: null, fps: 0, kbps: 0, recommended: 'low' })
  await open({ ok: true, kind: 'jpeg', firstFrameMs: 300, fps: 4, kbps: 600, recommended: 'medium' })
  assert.deepEqual(opened, ['high', 'high', 'high', 'medium'])
})
