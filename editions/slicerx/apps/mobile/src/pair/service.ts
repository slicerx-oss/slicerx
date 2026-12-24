// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// One pairing client per app run: the phone's identity, its paired computers, live connections
// to them, and the relay. Screens reach it through the hooks in ./index.ts.
import {
  connectRelay,
  createPairClient,
  createPairedPrinterHost,
  ensureIdentity,
  relayTokenSource,
  type RemoteQuota,
  type ApprovalView,
  type HostConnection,
  type MimirQuestion,
  type MimirState,
  type PairClient,
  type PairedHost,
  type PairedPrinterHost,
  type PlateCheck,
  type RelayConnection,
  type SliceWhere,
} from '@slicerx/pair'
import Constants from 'expo-constants'
import * as ExpoCrypto from 'expo-crypto'
import { Alert, AppState, Platform } from 'react-native'
import { relayBlock } from '../data/verified-card'
import { hookQuestions, type ComputerQuestion } from './questions'
import type { PocketHost } from '../host'
import { secureIdentityStore, securePairingStore } from './storage'

export interface HostState {
  host: PairedHost
  online: boolean
  slicing: readonly SliceWhere[]
}

/** An approval the computer raised that this phone may decide (Pilot on the computer, or another phone's job). */
export interface ComputerApproval {
  pairingId: string
  hostName: string
  view: ApprovalView
  /** How the phone reaches the computer right now. */
  via: 'lan' | 'relay'
  /** Call only from the approval card, after device auth. Signs the decision with this phone's key. */
  decide(decision: 'approve' | 'deny', opts?: { bedClear?: boolean }): Promise<void>
  /** A plate check for a start card, on a computer whose hub offers remote start. */
  checkPlate?: (printerId: string) => Promise<PlateCheck>
}

/** A computer's word that one of its requests was answered (`approval.resolved`), here or somewhere else. */
export interface ComputerResolved {
  pairingId: string
  requestId: string
  decision: 'approve' | 'deny' | 'expired'
  /** Who answered: a partner app's or a phone's name, or the kind of client. */
  by: string
  /** Which kind of client answered, when the computer says. */
  via?: 'app' | 'phone' | 'partner' | 'agent' | undefined
}

export interface PairService {
  client: PairClient
  enabled: boolean
  hosts(): HostState[]
  refresh(): Promise<void>
  connection(pairingId: string): Promise<HostConnection>
  /** The relay quota of the first computer reached over the relay, and later updates; null at home. */
  watchQuota(cb: (q: RemoteQuota | null) => void): () => void
  /** Sends removals that could not reach their computer. Resolves with how many went through. */
  retryRemovals(): Promise<number>
  /** The PrinterHost for one paired computer. Side effects need a token from `host.approvals`. */
  printers(pairingId: string): PairedPrinterHost
  /** The account relay, when signed in and a relay is configured. */
  accountRelay(): Promise<RelayConnection | null>
  onChange(cb: () => void): () => void
  onApproval(cb: (a: ComputerApproval) => void): () => void
  onResolved(cb: (r: ComputerResolved) => void): () => void
  /** The ids of the requests a computer still lists for this phone to decide. */
  openApprovals(pairingId: string): Promise<string[]>
  /** The question mimir waits on, from computers that offer it to this phone. */
  onQuestion(cb: (q: ComputerQuestion) => void): () => void
  /** Reads a computer's question again. Rejects with `not_supported` on a computer from before it existed. */
  mimirQuestions(pairingId: string): Promise<MimirState>
  /** Answers a computer's question: a choice id, or null for Cancel. Call only from the card's buttons. */
  mimirAnswer(pairingId: string, q: MimirQuestion, choiceId: string | null): Promise<void>
}

/** The edition config names the relay by its https URL; the relay itself speaks WebSocket. */
export function relaySocketUrl(url: string | null): string | null {
  if (!url) return null
  if (url.startsWith('https://')) return `wss://${url.slice(8)}`
  if (url.startsWith('http://')) return `ws://${url.slice(7)}`
  return url
}

/** Wait before a computer that is out of reach is tried again: soon after a drop, once the network changed over or a removal finished, then once a minute. */
const RETRY_FIRST_MS = 1000
const RETRY_LATER_MS = 60_000

const services = new WeakMap<PocketHost, Promise<PairService>>()

export function pairService(host: PocketHost): Promise<PairService> {
  let s = services.get(host)
  if (!s) {
    s = createService(host)
    services.set(host, s)
  }
  return s
}

async function createService(pocket: PocketHost): Promise<PairService> {
  const relayUrl = relaySocketUrl(pocket.edition.backend.relay)
  const env = { now: () => Date.now(), random: (n: number) => ExpoCrypto.getRandomValues(new Uint8Array(n)) }
  const platform = Platform.OS === 'android' ? 'android' : 'ios'
  const identity = await ensureIdentity(secureIdentityStore, env, Constants.deviceName ?? (platform === 'ios' ? 'iPhone' : 'Android phone'), platform)
  const store = securePairingStore()
  const session = await pocket.account.session().catch(() => null)

  // The relay takes a token minted for it alone, never the account session. Without a backend it
  // is the anonymous tier.
  const sb = pocket.edition.backend.supabase
  const relayToken = sb ? relayTokenSource({ backend: { url: sb.url, anonKey: sb.anonKey }, session: () => pocket.account.accessToken() }) : async () => null

  const relays = new Map<string, Promise<RelayConnection>>()
  const openRelay = (url: string): Promise<RelayConnection> => {
    let r = relays.get(url)
    if (!r) {
      // A connection that failed, or whose socket closed, is opened again on the next call.
      const forget = () => {
        if (relays.get(url) === opened) relays.delete(url)
      }
      const socket = (u: string) => {
        const ws = new WebSocket(u)
        ws.addEventListener('close', forget)
        return ws
      }
      const opened = connectRelay({ url, socket, token: relayToken })
      opened.catch(forget)
      relays.set(url, opened)
      r = opened
    }
    return r
  }

  const client = createPairClient({
    env,
    identity,
    store,
    relays: relayUrl ? [relayUrl] : [],
    ...(relayUrl ? { defaultRelay: relayUrl, openRelay } : {}),
    socket: (url) => new WebSocket(url),
    accountId: session?.userId ?? null,
  })
  pocket.account.onSessionChange((s) => client.setAccount(s?.userId ?? null))

  let states: HostState[] = []
  const live = new Map<string, Promise<HostConnection>>()
  const printerHosts = new Map<string, PairedPrinterHost>()
  const changed = new Set<() => void>()
  const approvalCbs = new Set<(a: ComputerApproval) => void>()
  const resolvedCbs = new Set<(r: ComputerResolved) => void>()
  /** Requests already handed to the screens, so a reconnect does not bring back a card the person closed. */
  const raised = new Set<string>()
  const questionCbs = new Set<(q: ComputerQuestion) => void>()
  const tellQuestion = (q: ComputerQuestion) => {
    for (const cb of [...questionCbs]) cb(q)
  }
  const notify = () => {
    for (const cb of [...changed]) cb()
  }

  const setOnline = (pairingId: string, online: boolean, slicing: readonly SliceWhere[] = []) => {
    states = states.map((s) => (s.host.pairingId === pairingId ? { ...s, online, slicing: online ? slicing : [] } : s))
    notify()
  }

  function connection(pairingId: string): Promise<HostConnection> {
    let c = live.get(pairingId)
    if (!c) {
      c = client.connect(pairingId).then((conn) => {
        setOnline(pairingId, true, conn.info.slicing)
        conn.onClose(() => {
          live.delete(pairingId)
          setOnline(pairingId, false)
          // With no computer online the app shows the demo fleet, and nothing there would ask for this one again. A fresh
          // drop is tried soon, however long another computer has been out of reach.
          wait = RETRY_FIRST_MS
          void reload().then(retryLater)
        })
        hookQuestions(conn, pairingId, tellQuestion)
        const raise = async (view: ApprovalView) => {
          raised.add(view.request.id)
          // Requests the printer adapter raised for this phone are answered by the adapter itself.
          if (await printerHosts.get(pairingId)?.ownsSettled(view.request.id)) return
          const a: ComputerApproval = {
            pairingId,
            hostName: conn.info.identity.name,
            view,
            via: conn.via,
            // A card can outlive the connection it came over, so its answer goes over the one there is by then.
            decide: async (d, o) => {
              const now = await connection(pairingId)
              // The card's own away-from-home rule was read on the way it came; the way there now can be the relay.
              const blocked = d === 'approve' ? relayBlock(view.request, now.via, view.remoteStart) : undefined
              if (blocked) throw new Error(blocked)
              await (d === 'approve' ? now.approve(view, { bedClear: o?.bedClear === true }) : now.deny(view))
            },
            ...(conn.info.remoteStart ? { checkPlate: async (printerId: string) => (await connection(pairingId)).plateCheck(printerId) } : {}),
          }
          for (const cb of [...approvalCbs]) cb(a)
        }
        conn.on('approval.request', raise)
        // The computer announces only new requests. One raised before this connection, such as the one a push
        // announced, is in its list.
        if (conn.info.rights.approve) {
          conn.approvals().then(
            (views) => {
              for (const v of views) if (!raised.has(v.request.id)) void raise(v)
            },
            () => undefined,
          )
        }
        conn.on('approval.resolved', (r) => {
          for (const cb of [...resolvedCbs]) cb({ pairingId, ...r })
        })
        return conn
      })
      c.catch(() => live.delete(pairingId))
      live.set(pairingId, c)
    }
    return c
  }

  async function reload(): Promise<void> {
    const hosts = await client.hosts()
    const prev = new Map(states.map((s) => [s.host.pairingId, s]))
    states = hosts
      .sort((a, b) => (b.lastSeenAt ?? b.createdAt) - (a.lastSeenAt ?? a.createdAt))
      .map((host) => ({ host, online: prev.get(host.pairingId)?.online ?? false, slicing: prev.get(host.pairingId)?.slicing ?? [] }))
    notify()
  }

  // A computer that dropped, or was not up yet, is tried again while the app is on the screen.
  let retry: ReturnType<typeof setTimeout> | undefined
  let wait = RETRY_FIRST_MS
  function retryLater(): void {
    clearTimeout(retry)
    if (states.every((s) => s.online || s.host.pendingRemoval)) {
      wait = RETRY_FIRST_MS
      return
    }
    retry = setTimeout(() => {
      if (AppState.currentState !== 'background') void service.refresh()
    }, wait)
    wait = RETRY_LATER_MS
  }

  client.onHostsChanged(() => void reload())
  await reload()

  const service: PairService = {
    client,
    enabled: pocket.edition.features.phonePairing && relayUrl !== null,
    hosts: () => states,
    async refresh() {
      await reload()
      await Promise.allSettled(states.map((s) => connection(s.host.pairingId)))
      retryLater()
    },
    connection,
    retryRemovals: () => client.retryRemovals().finally(() => void reload()),
    watchQuota(cb) {
      let live = true
      const offs: (() => void)[] = []
      void (async () => {
        for (const s of states) {
          if (!s.online || s.host.pendingRemoval) continue
          const conn = await connection(s.host.pairingId).catch(() => null)
          if (!conn || conn.via !== 'relay' || !live) continue
          offs.push(conn.on('remote.quota', (q) => cb(q)))
          const q = await conn.quota().catch(() => null)
          if (live) cb(q)
          return
        }
        if (live) cb(null)
      })()
      return () => {
        live = false
        for (const o of offs) o()
      }
    },
    printers(pairingId) {
      let p = printerHosts.get(pairingId)
      if (!p) {
        p = createPairedPrinterHost({
          connection: () => connection(pairingId),
          local: pocket.approvals,
          // A start asks the person, in their own tap, whether the plate is clear. Closing the dialog is a no.
          confirmBedClear: () =>
            new Promise<boolean>((resolve) => {
              Alert.alert('Is the build plate clear?', 'Confirm the plate is empty and the right one is on the printer.', [
                { text: 'Not yet', style: 'cancel', onPress: () => resolve(false) },
                { text: 'Plate is clear', onPress: () => resolve(true) },
              ], { cancelable: true, onDismiss: () => resolve(false) })
            }),
        })
        printerHosts.set(pairingId, p)
      }
      return p
    },
    async accountRelay() {
      if (!relayUrl || !(await pocket.account.session())) return null
      return openRelay(relayUrl).catch(() => null)
    },
    onChange(cb) {
      changed.add(cb)
      return () => changed.delete(cb)
    },
    onApproval(cb) {
      approvalCbs.add(cb)
      return () => approvalCbs.delete(cb)
    },
    onResolved(cb) {
      resolvedCbs.add(cb)
      return () => resolvedCbs.delete(cb)
    },
    async openApprovals(pairingId) {
      return (await (await connection(pairingId)).approvals()).map((v) => v.request.id)
    },
    onQuestion(cb) {
      questionCbs.add(cb)
      return () => questionCbs.delete(cb)
    },
    async mimirQuestions(pairingId) {
      return (await connection(pairingId)).mimirQuestions()
    },
    async mimirAnswer(pairingId, q, choiceId) {
      await (await connection(pairingId)).mimirAnswer(q, choiceId)
    },
  }
  void service.refresh()
  // A computer that could not be reached then may be by the time the person comes back to the app.
  AppState.addEventListener('change', (state) => {
    if (state === 'active') void service.refresh()
  })
  return service
}
