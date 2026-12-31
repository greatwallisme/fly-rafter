/** The `mcpManager` Remote namespace (dsh `@deepseek-ai/dsh-mcp-manager`):
 * the management-surface server list stream plus the restart and probe
 * commands. The service owns the fleet and its cleanup records; this module
 * only shapes the wire values and validates the stream frames. */

import { callApi } from './rpc.ts'
import type { RpcCaller } from '../transport/rpc.ts'
import type { RemoteStreamMuxClient } from '../transport/index.ts'
import { validationError } from './errors.ts'

/** One generation's cleanup result (dsh `McpCloseResult`). */
export interface McpCloseResult {
  readonly closeConfirmed: boolean
  readonly cleanupError?: string
}

/** One managed server's runtime status (dsh `McpManagedServerStatus`). */
export type McpServerStatus =
  | { readonly state: 'disabled' }
  | { readonly state: 'connecting'; readonly attempt: number }
  | { readonly state: 'connected'; readonly toolCount: number; readonly connectedAt: number }
  | {
    readonly state: 'reconnecting'
    readonly attempt: number
    readonly maxAttempts: number
    readonly nextRetryAtMs: number
    readonly lastError: string
  }
  | { readonly state: 'failed'; readonly reason: string; readonly lastError?: string; readonly result?: McpCloseResult }
  | { readonly state: 'closed'; readonly result: McpCloseResult }

/** One managed server as a management surface lists it. */
export interface McpServerView {
  readonly name: string
  readonly configured: boolean
  readonly status: McpServerStatus
  readonly authorization?: unknown
}

/** One probe outcome (dsh `McpProbeResult`). */
export interface McpProbeResult {
  readonly ok: boolean
  readonly stage?: 'connect' | 'list'
  readonly message?: string
  readonly toolNames?: readonly string[]
  readonly truncated?: boolean
  readonly durationMs?: number
  readonly closeConfirmed: boolean
  readonly cleanupError?: string
}

/** Validates one `mcpManager/watch` frame (a complete server list). */
export function parseMcpServerList(value: unknown): readonly McpServerView[] {
  if (!Array.isArray(value)) throw validationError('mcpManager/watch: frame must be a server list')
  for (const row of value) {
    if (typeof row !== 'object' || row === null) {
      throw validationError('mcpManager/watch: invalid server row')
    }
    const server = row as Record<string, unknown>
    if (typeof server.name !== 'string'
      || typeof server.configured !== 'boolean'
      || typeof server.status !== 'object'
      || server.status === null
      || typeof (server.status as Record<string, unknown>).state !== 'string') {
      throw validationError('mcpManager/watch: invalid server row fields')
    }
  }
  return value as readonly McpServerView[]
}

/** Rebuilds one server from its current entry, resetting its reconnect budget. */
export async function mcpManagerRestart(
  rpc: RpcCaller,
  name: string,
  signal?: AbortSignal,
): Promise<void> {
  await callApi<unknown>(rpc, 'mcpManager/restart', { name }, signal)
}

/** Probes one configured server without touching its live instance. */
export function mcpManagerProbe(
  rpc: RpcCaller,
  name: string,
  signal?: AbortSignal,
): Promise<McpProbeResult> {
  return callApi<McpProbeResult>(rpc, 'mcpManager/probe', { name }, signal)
}

/** The MCP manager management surface the web client composes. */
export interface McpManagerApi {
  watch(signal: AbortSignal): AsyncGenerator<readonly McpServerView[], void, void>
  restart(name: string, signal?: AbortSignal): Promise<void>
  probe(name: string, signal?: AbortSignal): Promise<McpProbeResult>
}

/** Composes the unary commands and the mux watch stream. */
export function createMcpManagerApi(
  rpc: RpcCaller,
  mux: RemoteStreamMuxClient,
): McpManagerApi {
  return {
    restart: (name, signal) => mcpManagerRestart(rpc, name, signal),
    probe: (name, signal) => mcpManagerProbe(rpc, name, signal),
    async *watch(signal) {
      for await (const value of mux.open('mcpManager/watch', { args: {} }, signal)) {
        yield parseMcpServerList(value)
      }
    },
  }
}
