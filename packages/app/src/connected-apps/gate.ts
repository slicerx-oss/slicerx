// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Which printer connections to offer given the connected apps that are added. Kept apart from the app list
// (registry.ts) so printer setup, which loads with the shell, does not carry the apps' descriptions.
// The connection methods alone: the catalog's model list stays out of the startup shell.
import { CONNECTION_METHODS } from '@slicerx/printer-catalog/methods'
import type { ConnectionId } from '@slicerx/printer-catalog'

/** The app a connection goes through, if any. */
export function appForConnection(id: ConnectionId): string | undefined {
  return CONNECTION_METHODS.find((m) => m.id === id)?.requiresApp
}

/** The connections to offer: one that goes through an app shows only once that app is added. Order is kept. */
export function offeredConnections(choices: readonly ConnectionId[], added: ReadonlySet<string>): ConnectionId[] {
  return choices.filter((id) => {
    const app = appForConnection(id)
    return app === undefined || added.has(app)
  })
}

/** The port an address names, also the usual one of http or https, which a URL reads as none. */
export function typedPort(address: string): string | undefined {
  return /^[a-z]+:\/\/[^/?#]*:(\d+)(?:[/?#]|$)/i.exec(address)?.[1]
}

/** `host:port` of an app's address, for a printer form whose connection goes through that app. */
export function appHostPort(baseUrl: string): string {
  try {
    const u = new URL(baseUrl)
    const port = u.port || typedPort(baseUrl)
    return port ? `${u.hostname}:${port}` : u.hostname
  } catch {
    return ''
  }
}
