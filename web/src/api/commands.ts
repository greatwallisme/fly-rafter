/** The slash-command RPC face (W6-b, REQ-FR-WEB-W6B-3/4): `commands.list`
 * over the `/api` envelope.
 *
 * `commands.execute` rides the existing interaction API (`commandsExecute`),
 * so this module only owns the catalogue read and its cache. The cache is
 * dropped whenever a forwarded `commands/change` frame arrives (dsh
 * `directory.invalidateAll`).
 */

import { callApi } from './rpc.ts'
import type { RpcCaller } from '../transport/rpc.ts'
import type { HostDescriptor } from '../components/slash/catalogue.ts'

/** The `commands.list` reply (the descriptor rows, name-ascending). */
export interface CommandListValue {
  readonly commands: readonly HostDescriptor[]
}

/** One catalogue read, deduplicated per session generation. */
export class CommandCatalogue {
  private readonly cache = new Map<string, readonly HostDescriptor[]>()
  private readonly inflight = new Map<string, Promise<readonly HostDescriptor[]>>()
  private generation = 0

  /** @param rpc - the `/api` caller. */
  constructor(private readonly rpc: RpcCaller) {}

  /**
   * Read the session's effective catalogue, reusing a warm entry.
   * @param agentId - the session id the `lookup:agent` parameter carries.
   * @param signal - the menu's fetch lifetime; an aborted read resolves the
   * warm value (or none) without publishing a partial one.
   * @returns the descriptor rows in catalog order.
   */
  async list(agentId: string, signal?: AbortSignal): Promise<readonly HostDescriptor[]> {
    const key = `${String(this.generation)}:${agentId}`
    const warm = this.cache.get(key)
    if (warm !== undefined) return warm
    const pending = this.inflight.get(key)
    if (pending !== undefined) return pending
    const generation = this.generation
    const request = callApi<CommandListValue>(this.rpc, 'commands/list', { agentId }, signal)
      .then((value) => {
        const rows = value.commands ?? []
        if (generation === this.generation) this.cache.set(key, rows)
        return rows
      })
      .finally(() => {
        this.inflight.delete(key)
      })
    this.inflight.set(key, request)
    return request
  }

  /**
   * Drop every warm entry (a `commands/change` frame, or a reconnect where
   * the host generation changed).
   * @param resetGeneration - whether to also void in-flight settlements.
   */
  invalidate(resetGeneration: boolean): void {
    if (resetGeneration) this.generation += 1
    this.cache.clear()
    this.inflight.clear()
  }
}
