// Rust guideline compliant 2026-11-26
/** The jobs api surface (W4-c; appendix v3 §8.5 row 4).
 *
 * The three `@Remote` faces compose the transport `rpc.call('/api', …)`
 * with the dsh `{args}` wrapper; the value shapes are the dsh
 * `JobView`/`JobChunk` unions verbatim (camelCase keys). The two
 * streams ride the mux with the adapter-poll tail: the opening frame
 * arrives with the open, the increments arrive through the gateway's
 * poll of the adapter tail. The kill value shape
 * (`{outcome:'requested'|'already-finished'}`) is a value, not an
 * error; a `job/not-found` refusal raises `ApiError` verbatim.
 */

import { callApi } from './rpc.ts'
import type { RpcCaller } from '../transport/rpc.ts'

/** One output chunk of a job's ring (the dsh `JobChunk`). */
export interface JobChunk {
  readonly at: number
  readonly text: string
  readonly channel?: 'stdout' | 'stderr' | 'log'
  readonly gapBefore?: true
}

/** The ring coordinates and spill files behind one job's output. */
export interface JobOutputFacts {
  readonly total: number
  readonly earliest: number
  readonly spillPaths?: readonly string[]
}

/** One job's read-only projection (the dsh `JobView`). */
export interface JobView {
  readonly id: string
  readonly kind: string
  readonly label: string
  readonly owner?: string
  readonly outputLimitBytes?: number
  readonly status: 'running' | 'stopping' | 'completed' | 'killed' | 'failed'
  readonly progress?: string
  readonly detail?: string
  readonly startedAt: number
  readonly finishedAt?: number
  readonly output: JobOutputFacts
}

/** One roster frame: the complete visible set after a lifecycle change
 * (whole-set replacement; a reconnect's first frame is already the
 * truth). */
export interface JobListFrame {
  readonly type: 'rows'
  readonly jobs: readonly JobView[]
}

/** The receipt after the registry accepted the human kill. */
export interface JobKillValue {
  readonly outcome: 'requested' | 'already-finished'
}

/** One observation frame: the anchor, coalesced output batches, and
 * the terminal status. */
export type JobFollowFrame =
  | { readonly type: 'opened', readonly job: JobView, readonly from: number }
  | { readonly type: 'output', readonly chunks: readonly JobChunk[], readonly next: number, readonly lossy?: true }
  | { readonly type: 'status', readonly job: JobView }

/** Kills one background job on the human's behalf (the reason records
 * `cancelled by the user`; the owning agent still receives its
 * completion notice). */
export function jobKill(rpc: RpcCaller, sessionId: string, jobId: string): Promise<JobKillValue> {
  return callApi<JobKillValue>(rpc, 'job/kill', { sessionId, jobId })
}

/** The mux open face the jobs streams ride (injected so tests script
 * frames). */
export interface JobStreams {
  openJobStream(
    endpoint: 'job/list' | 'job/follow',
    args: Record<string, unknown>,
    signal: AbortSignal,
  ): AsyncIterable<JobListFrame | JobFollowFrame>
}

/** Consumes one roster generation: every frame is the whole visible
 * set (the replacement judgment; the caller re-runs the loop on
 * connection flip). */
export async function runJobList(
  streams: JobStreams,
  sessionId: string,
  signal: AbortSignal,
  onRows: (jobs: readonly JobView[]) => void,
): Promise<void> {
  for await (const frame of streams.openJobStream('job/list', { sessionId }, signal)) {
    if (frame.type === 'rows') onRows(frame.jobs)
  }
}

/** Consumes one observation generation: the anchor, coalesced output,
 * then the terminal status before the stream closes. */
export async function runJobFollow(
  streams: JobStreams,
  sessionId: string | undefined,
  jobId: string,
  signal: AbortSignal,
  onFrame: (frame: JobFollowFrame) => void,
): Promise<void> {
  for await (const frame of streams.openJobStream('job/follow', { sessionId, jobId }, signal)) {
    if (frame.type !== 'rows') onFrame(frame)
  }
}
