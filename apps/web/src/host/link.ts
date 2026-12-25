// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// The printer bridge for the app entries: sx-link over a local WebSocket, through @slicerx/link-client.
// The browser build asks for the pairing code sx-link printed; the desktop build starts its own bridge
// and passes the address and code it got from the shell.
import { connectPinned, shellLinkOptions, webKitGtk, type BridgeConnector, type ConnectedBridge } from '@slicerx/app'
import { createPrinterSetup } from '@slicerx/connect'
import { connectLink, linkCameraStreams, type LinkHost } from '@slicerx/link-client'

type Remote = NonNullable<ConnectedBridge['remote']>

function hasRemote(link: LinkHost): link is LinkHost & { remote: Remote } {
  const r = (link as { remote?: Partial<Remote> }).remote
  return typeof r?.status === 'function' && typeof r.configure === 'function' && typeof r.pairings?.put === 'function'
}

/** What the app takes from a connected bridge. */
export function wrapLink(link: LinkHost, relay?: string | null, opts: { appLink?: boolean } = {}): ConnectedBridge {
  const setup = createPrinterSetup(link)
  return {
    printers: link,
    approvals: link.approvals,
    // How approved hub cards ended, so the app can say when the hub could not carry one out.
    ...(typeof (link as { onApprovalDone?: unknown }).onApprovalDone === 'function' ? { onApprovalDone: (cb: Parameters<LinkHost['onApprovalDone']>[0]) => link.onApprovalDone(cb) } : {}),
    // The Linux web view's page process aborts on a <video>, so it gets the canvas itself.
    streams: linkCameraStreams(link, { canvas: webKitGtk() }),
    setup: {
      discover: (opts) => setup.discover(opts),
      probe: (host, opts) => setup.probe(host, opts),
      testConnection: (c) => setup.testConnection(c),
      addPrinter: (input) => setup.addPrinter(input),
      setTunnel: (printerId, connection) => setup.setTunnel(printerId, connection),
    },
    // The hub's remote access methods ride along when this link client has them.
    // The edition names its relay as an https URL; the hub dials it as a WebSocket.
    ...(hasRemote(link) ? { remote: link.remote, relayUrl: relay ? relay.replace(/^http/, 'ws') : null } : {}),
    // Phone access: the hub's LAN listener, camera and push registrations go to paired phones.
    ...(typeof (link as { watch?: { setHuginn?: unknown } }).watch?.setHuginn === 'function' ? { watch: { huginnPrinters: () => link.watch.huginnPrinters(), setHuginn: (id: string, on: boolean) => link.watch.setHuginn(id, on) } } : {}),
    // Connected apps (Spoolman, BamBuddy) set up from Settings, Connected apps.
    ...(typeof (link as { listServices?: unknown }).listServices === 'function'
      ? {
          services: {
            list: () => link.listServices(),
            configure: (id: 'spoolman' | 'home-assistant' | 'bambuddy', url: string, secretRef?: string) => link.configureService(id, url, secretRef),
            remove: (id: string) => link.removeService(id),
            ...(typeof (link as { checkService?: unknown }).checkService === 'function' ? { check: (id: 'bambuddy') => link.checkService(id) } : {}),
          },
        }
      : {}),
    // The hub's experimental connectors switch (Settings, Connected apps, in Developer mode).
    ...(typeof (link as { settings?: { get?: unknown } }).settings?.get === 'function'
      ? { hubSettings: { get: () => link.settings.get(), set: (patch: { experimentalConnectors: boolean }) => link.settings.set(patch) } }
      : {}),
    pair: link.pair,
    camera: link.camera as unknown as NonNullable<ConnectedBridge['camera']>,
    push: link.push,
    secrets: { has: (n) => link.hasSecret(n), set: (n, v) => link.setSecret(n, v), delete: (n) => link.deleteSecret(n) },
    ...(link.hubKey ? { hubKey: link.hubKey } : {}),
    // Partner app keys and the Devices list.
    ...(typeof (link as { clients?: { create?: unknown } }).clients?.create === 'function'
      ? {
          clients: {
            async createPartner(name: string) {
              const r = await link.clients.create(name, 'agent', { partner: true })
              if (!r.clientKey || !r.partner) throw new Error('This printer bridge is too old for partner app keys. Update the app.')
              return { clientId: r.clientId, clientKey: r.clientKey }
            },
            list: () => link.clients.list(),
            revoke: (id: string) => link.clients.revoke(id),
          },
        }
      : {}),
    // Partner routes in Settings, Devices: the person sees and closes them.
    ...(typeof (link as { partnerRoutes?: { list?: unknown } }).partnerRoutes?.list === 'function'
      ? {
          partnerRoutes: {
            list: async () => (await link.partnerRoutes.list()).routes,
            close: async (id: string) => void (await link.partnerRoutes.close(id)),
            onChanged: (cb: () => void) => link.partnerRoutes.onChanged(() => cb()),
          },
        }
      : {}),
    // The app link: the desktop app hosts it; the browser build never does.
    ...(opts.appLink && typeof (link as { appLink?: { host?: unknown } }).appLink?.host === 'function'
      ? {
          appLink: {
            isOn: async () => (await link.settings.get()).appLink === true,
            setOn: async (on: boolean) => (await link.settings.set({ appLink: on })).appLink === true,
            host: () => link.appLink.host(),
            onCall: (cb) => link.appLink.onCall(cb),
            onAsk: (cb) => link.appLink.onAsk(cb),
            onAskEnded: (cb) => link.appLink.onAskEnded(cb),
            reply: (id, out) => link.appLink.reply(id, out),
            answer: (id, d) => link.appLink.answer(id, d),
            ...(typeof (link.appLink as { onPhoneAnswer?: unknown }).onPhoneAnswer === 'function'
              ? { onPhoneAnswer: (cb: Parameters<typeof link.appLink.onPhoneAnswer>[0]) => link.appLink.onPhoneAnswer(cb), mimirState: (st: Parameters<typeof link.appLink.mimirState>[0]) => link.appLink.mimirState(st) }
              : {}),
            grants: () => link.appLink.grants(),
            revoke: (id) => link.appLink.revoke(id),
          } satisfies NonNullable<ConnectedBridge['appLink']>,
        }
      : {}),
    // The app reconnects a connection that dropped.
    ...(typeof (link as { onDisconnect?: unknown }).onDisconnect === 'function' ? { onDisconnect: (cb: (info: { requested: boolean }) => void) => link.onDisconnect(cb) } : {}),
    close: () => link.close(),
  }
}

/** Browser: the person runs sx-link and types its code. */
export function browserBridge(url?: string, relay?: string | null): BridgeConnector {
  // The code accepted in this session, so a connection that drops reconnects without asking. Never stored.
  let accepted: string | undefined
  return {
    automatic: false,
    ...(url ? { url } : {}),
    async connect(code) {
      const use = code ?? accepted
      if (!use) throw new Error('Enter the pairing code sx-link printed.')
      // The first pairing pins the hub's key for this address; later connects pass it and refuse a hub that cannot sign.
      const bridge = wrapLink(await connectPinned(connectLink, { code: use, ...(url ? { url } : {}) }), relay)
      accepted = use
      return bridge
    },
    canReconnect: () => accepted !== undefined,
  }
}

/** Desktop: the shell starts the bridge and says where it listens and which code to use. */
export function shellBridge(start: () => Promise<{ url: string; code: string; hubKey?: string }>, relay?: string | null): BridgeConnector {
  return {
    automatic: true,
    async connect() {
      // The shell started this hub and knows its key, so the client refuses anything else on the port.
      return wrapLink(await connectLink(shellLinkOptions(await start())), relay, { appLink: true })
    },
  }
}
