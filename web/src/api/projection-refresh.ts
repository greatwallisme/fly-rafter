/** Session projections refresh with dsh snapshot/cached/change-feed semantics. */
import { unavailableError } from './errors.ts'
import { callApi } from './rpc.ts'
import { projectionStores } from '../state/projections.ts'
import type { RpcCaller } from '../transport/rpc.ts'
interface ProjectionSnapshot { readonly values?: Readonly<Record<string, unknown>> }
const tasks = new Map<string, Promise<Readonly<Record<string, unknown>>>>()
/** Live aggregate asOfSeq is the minimum of different per-key ages, not a per-key
 * version: use it only as the framework's cached read; the control change feed
 * owns sequenced updates. Cold reads may later be upgraded by that feed. */
export async function refreshSessionProjections(
  rpc: RpcCaller,
  sessionId: string,
  signal?: AbortSignal,
  force = false,
): Promise<Readonly<Record<string, unknown>>> {
  const running = tasks.get(sessionId)
  if (running !== undefined) {
    if (!force) return running
    // A write-triggered refresh must not coalesce onto a read that started
    // before the write: wait for it to settle, then start a fresh read.
    await running.catch(() => {})
  }
  const task = (async () => {
    const value = await callApi<ProjectionSnapshot | null>(rpc, 'session/projections', { sessionId }, signal)
    if (value === null || value.values === undefined) throw unavailableError('会话投影不可用')
    projectionStores.store(sessionId).applyCached(value.values)
    return value.values
  })().finally(() => { if (tasks.get(sessionId) === task) tasks.delete(sessionId) })
  tasks.set(sessionId, task)
  return task
}
