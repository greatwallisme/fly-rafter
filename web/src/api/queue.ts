/** Queue mutations for one session's persistent agent inbox. */

import { callApi } from './rpc.ts'
import type { RpcCaller } from '../transport/index.ts'
import type { ApiError } from './rpc.ts'

export type QueueAction = { readonly kind: 'steer' } | { readonly kind: 'remove' }
  | { readonly kind: 'edit', readonly content: readonly { readonly type: 'text', readonly text: string }[] }

/** Update the exact pending occurrence; `session/steer-unavailable` and a
 * claimed id converge for Steer (the dsh Conversation service pre-admission race rule). */
export async function updateSessionQueue(
  rpc: RpcCaller,
  sessionId: string,
  itemId: string,
  action: QueueAction,
): Promise<boolean> {
  try {
    await callApi(rpc, 'session/updateQueue', { sessionId, itemId, action })
    return true
  } catch (error) {
    const candidate = error as Partial<ApiError>
    if (action.kind === 'steer'
      && (candidate.code === 'session/steer-unavailable' || candidate.code === 'session/queue-item-not-found')) return false
    throw error
  }
}

const steerLoops = new Map<string, Promise<void>>()

/** Steer a FIFO snapshot once; a converged rejection closes the whole loop,
 * exactly as dsh's QueueDock action (later rows are not moved after the turn tail). */
export function steerAll(
  rpc: RpcCaller,
  sessionId: string,
  itemIds: readonly string[],
): Promise<void> {
  const prior = steerLoops.get(sessionId)
  if (prior !== undefined) return prior
  const loop = (async () => {
    for (const itemId of itemIds) {
      if (!await updateSessionQueue(rpc, sessionId, itemId, { kind: 'steer' })) return
    }
  })()
  steerLoops.set(sessionId, loop)
  void loop.finally(() => {
    if (steerLoops.get(sessionId) === loop) steerLoops.delete(sessionId)
  })
  return loop
}
