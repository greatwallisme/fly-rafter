/** The session namespace call face over the W1-e-2 transport (W1-e-3).
 *
 * Every helper composes `RpcCaller.call('/api', ...)` and unwraps the
 * `ConnectionRpcResult` envelope: `ok:true` carries the value, `ok:false`
 * raises the structured failure triple verbatim (code/message/details) so a
 * component renders the backend's business code instead of a fabricated
 * result. The request shapes are the wire documents the fr-web-api adapter
 * validates (REQ-FR-WEB-SESSION descriptors).
 */

import type { ConnectionRpcResult, RpcCaller, RpcFailureError } from '../transport/index.ts'

/** The `/api` channel every session call rides. */
export const API_CHANNEL = '/api'

/** The structured failure triple a component renders verbatim. */
export type ApiFailure = RpcFailureError

/** The error one failed session call raises (the envelope failure verbatim). */
export class ApiError extends Error {
  constructor(
    readonly code: string,
    message: string,
    readonly details: Record<string, unknown>,
  ) {
    super(message)
    this.name = 'ApiError'
  }
}

/** Unwrap one response envelope: the value, or the failure triple as ApiError. */
export function unwrap<T>(result: ConnectionRpcResult<T>): T {
  if (result.ok) return result.value
  throw new ApiError(result.error.code, result.error.message, result.error.details)
}

/** Call one `/api` endpoint and unwrap the envelope. The wire payload is the
 * dsh `{args}` wrapper (fr-wire `JsonRequest::args` enforces the single-key
 * object), so every call wraps its arguments document. */
export async function callApi<T>(
  rpc: RpcCaller,
  endpoint: string,
  args: unknown,
  signal?: AbortSignal,
): Promise<T> {
  return unwrap<T>(await rpc.call(API_CHANNEL, endpoint, { args }, signal) as ConnectionRpcResult<T>)
}

/** One session-list row (the dsh `SessionSummary` projection fields fr serves). */
export interface SessionSummaryRow {
  readonly sessionId: string
  readonly updatedAt: number
  readonly agentAvailable: boolean
  readonly running: boolean
  readonly blank: boolean
  /** The durable `session/title` fold; absent until the title service has
   * folded one, in which case `displayTitleOf` falls back to the cwd basename
   * and then the id. */
  readonly title?: string
  readonly parentSessionId?: string
  readonly origin?: 'subagent'
  readonly cwd?: string
  /** Summary projection hints (dsh `SessionProjectionHints`): live blocks are
   * `sequenced`, cached header-only blocks are `cached`. */
  readonly projections?: {
    readonly kind: 'cached' | 'sequenced'
    readonly asOfSeq: number
    readonly values: Readonly<Record<string, unknown>>
  }
}

/** The `session.list` reply. */
export interface SessionListValue {
  readonly items: readonly SessionSummaryRow[]
}

/** One durable subagent address (the dsh `SubagentAddress`). */
export interface SubagentAddress {
  readonly kind: 'subagent'
  readonly childSessionId: string
  readonly parentSessionId: string
  /** The child's descriptor mode; `unknown` is resolved when its history loads. */
  readonly mode: 'one-shot' | 'continuable' | 'unknown'
}

/** One durable session address (the dsh `SessionAddress` union). */
export type SessionAddress =
  | { readonly kind: 'session', readonly sessionId: string }
  | SubagentAddress

/** The plain address document one ordinary session-scoped call carries. */
export function sessionAddress(sessionId: string): SessionAddress {
  return { kind: 'session', sessionId }
}

/** The address for one session ROW: a subagent child addresses itself through
 * its durable parent (the dsh `sessionAddress()`: `this.address === undefined
 * ? {kind:'session'} : {kind:'subagent', ...this.address}`).
 *
 * The read faces reject a plain address on a child (`session/agent-busy`,
 * "use subagent delivery for this child session"), so the caller must build
 * the subagent shape or the child timeline never loads. */
export function sessionAddressOf(row: {
  readonly sessionId: string
  readonly origin?: 'subagent'
  readonly parentSessionId?: string
}): SessionAddress {
  if (row.origin !== 'subagent') return { kind: 'session', sessionId: row.sessionId }
  if (row.parentSessionId === undefined) {
    // A child row without its parent cannot be addressed at all: the durable
    // parent is the only route the read faces accept.
    return { kind: 'session', sessionId: row.sessionId }
  }
  return {
    kind: 'subagent',
    childSessionId: row.sessionId,
    parentSessionId: row.parentSessionId,
    mode: 'unknown',
  }
}

/** The `session.page` reply (records plus whether an earlier cut exists). */
export interface SessionPageValue {
  readonly records: readonly unknown[]
  readonly hasMore: boolean
}

/** The `session.prompt` reply. */
export interface SessionPromptValue {
  readonly accepted: true
}

/** The `session.prompt` request document (dsh `SessionPromptRequest` verbatim). */
export interface SessionPromptRequest {
  /** Client-minted identity persisted on the exact accepted user message. */
  readonly requestId: string
  readonly sessionId: string
  readonly mode: 'queue' | 'steer'
  /** At least one non-whitespace text part or attachment. */
  readonly content: readonly { readonly type: 'text', readonly text: string }[]
  /** UTC or a valid IANA Area/Location name. */
  readonly clientTimeZone?: string
}

/** The browser time zone (the dsh canonical `clientTimeZone` source). */
export function clientTimeZone(): string {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC'
  } catch {
    return 'UTC'
  }
}

/** The read face the session components compose (all via `callApi`). */
export interface SessionApi {
  /** `session.list`: visible rows, backend-ordered. */
  list(signal?: AbortSignal): Promise<SessionListValue>
  /** `session.create`: open a session; the reply carries the identity.
   * `agentPreset` names the preset the session composes (the backend
   * resolves the roster default when absent — the dsh composeAgent
   * defaultId arm). `workspaceId` names the roster workspace the session
   * binds (its path becomes the cwd — the dsh SessionCommandController
   * location arm; the backend accepts workspaceId or cwd, never both,
   * and refuses an unknown id as `workspace/not-found`).
   */
  create(args: { cwd?: string, workspaceId?: string, sessionId?: string, agentPreset?: string }, signal?: AbortSignal): Promise<Record<string, unknown>>
  /** `session.page`: one message-aligned backwards history page. */
  page(args: {
    address: SessionAddress
    throughSeq: number
    beforeSeq?: number
    maxMessages?: number
    turnWindow?: { minMessages: number, minTurns: number }
  }, signal?: AbortSignal): Promise<SessionPageValue>
  /** `session.prompt`: enter the target agent's inbox. */
  prompt(request: SessionPromptRequest, signal?: AbortSignal): Promise<SessionPromptValue>
  /** `session.cancel`: stop the running turn. */
  cancel(args: { sessionId: string }, signal?: AbortSignal): Promise<Record<string, unknown>>
  /** `session.projections`: one session's client-view projection values. */
  projections(args: { sessionId: string }, signal?: AbortSignal): Promise<unknown>
}

/** One goal CAS reference (the dsh `GoalRef`). */
export interface GoalRef {
  readonly id: string
  readonly revision: number
}

/** One goal view (the dsh `GoalView` FLAT shape: the snapshot fields at the
 * top level plus the counters/timestamps; `goals.get` and every mutation
 * answers this). */
export interface GoalViewValue {
  readonly id: string
  readonly revision: number
  readonly objective: string
  readonly phase: 'active' | 'paused' | 'blocked' | 'complete'
  readonly maxGoalRounds: number
  readonly blockedReason?: { readonly code: string, readonly message: string }
  readonly roundsStarted: number
  readonly createdAt: number
  readonly updatedAt: number
  readonly activation?: 'armed' | 'disarmed'
}

/** The interaction/aux face the plan chip and the goal bar compose
 * (the W2-e adapter endpoints over the same `/api` seat). */
export interface InteractionApi {
  /** `commands.execute`: an unmatched line answers `null`. */
  commandsExecute(args: {
    agentId: string
    line: string
    submittedAttachments?: readonly unknown[]
  }, signal?: AbortSignal): Promise<unknown>
  /** `goals.get`: the current goal or null. */
  goalsGet(args: { agentId: string }, signal?: AbortSignal): Promise<{ goal: GoalViewValue | null }>
  /** `goals.edit`: replace the objective (CAS by ref). */
  goalsEdit(args: { agentId: string, ref: GoalRef, request: { objective: string } }, signal?: AbortSignal): Promise<{ goal: GoalViewValue }>
  /** `goals.pause` / `goals.resume` / `goals.clear`. */
  goalsPause(args: { agentId: string, ref: GoalRef }, signal?: AbortSignal): Promise<{ goal: GoalViewValue }>
  goalsResume(args: { agentId: string, ref: GoalRef }, signal?: AbortSignal): Promise<{ goal: GoalViewValue }>
  goalsClear(args: { agentId: string, ref: GoalRef }, signal?: AbortSignal): Promise<Record<string, unknown>>
}

/** Compose the session API over one caller. */
export function createSessionApi(rpc: RpcCaller): SessionApi {
  return {
    list: (signal) => callApi<SessionListValue>(rpc, 'session/list', {}, signal),
    create: (args, signal) => callApi(rpc, 'session/create', args, signal),
    page: (args, signal) => callApi<SessionPageValue>(rpc, 'session/events', args, signal),
    prompt: (request, signal) => callApi<SessionPromptValue>(rpc, 'session/prompt', request, signal),
    cancel: (args, signal) => callApi(rpc, 'session/cancel', args, signal),
    projections: (args, signal) => callApi(rpc, 'session/projections', args, signal),
  }
}

/** Compose the interaction/aux API over one caller. */
export function createInteractionApi(rpc: RpcCaller): InteractionApi {
  return {
    commandsExecute: (args, signal) => callApi(rpc, 'commands/execute', args, signal),
    goalsGet: (args, signal) => callApi(rpc, 'goals/get', args, signal),
    goalsEdit: (args, signal) => callApi(rpc, 'goals/edit', args, signal),
    goalsPause: (args, signal) => callApi(rpc, 'goals/pause', args, signal),
    goalsResume: (args, signal) => callApi(rpc, 'goals/resume', args, signal),
    goalsClear: (args, signal) => callApi(rpc, 'goals/clear', args, signal),
  }
}

/** One export download outcome (the helper's terminal presentation). */
export type ExportOutcome =
  | { readonly kind: 'saved', readonly filename: string, readonly blob: Blob }
  | { readonly kind: 'failed', readonly reason: string }

/** Downloads one session export through the W1-d exact route (the dsh
 * `GET /api/session.export?sessionId=...` ZIP; the auth cookie rides
 * same-origin). A non-2xx presents the failure text — no fabricated
 * download. `fetchImpl` is the injectable fetch seam (the vitest double
 * replaces it; production uses the global). The browser download anchor
 * lives in `saveBlob` (the DOM face; node callers take the blob). */
export async function downloadSessionExport(
  sessionId: string,
  fetchImpl: (input: string, init?: { credentials?: 'include' }) => Promise<Response> = fetch,
): Promise<ExportOutcome> {
  let response: Response
  try {
    response = await fetchImpl(`/api/session.export?sessionId=${encodeURIComponent(sessionId)}`, {
      credentials: 'include',
    })
  } catch (error) {
    return { kind: 'failed', reason: error instanceof Error ? error.message : String(error) }
  }
  if (!response.ok) {
    const text = await response.text().catch(() => '')
    return { kind: 'failed', reason: `session.export ${response.status}${text === '' ? '' : `: ${text}`}` }
  }
  const disposition = response.headers.get('content-disposition') ?? ''
  const utf8 = /filename\*=UTF-8''([^;]+)/i.exec(disposition)
  const plain = /filename="?([^";]+)"?/i.exec(disposition)
  const filename = utf8?.[1] ?? plain?.[1] ?? `session-${sessionId}.zip`
  const filenameDecoded = (() => {
    try {
      return decodeURIComponent(filename)
    } catch {
      return filename
    }
  })()
  try {
    const blob = await response.blob()
    return { kind: 'saved', filename: filenameDecoded, blob }
  } catch (error) {
    // A truncated body (the proxy-interruption arm) fails the download —
    // never a fabricated save.
    return { kind: 'failed', reason: error instanceof Error ? error.message : String(error) }
  }
}

/** Triggers the browser download for one fetched export (the DOM face of
 * `downloadSessionExport`; a node caller skips this). */
export function saveExportBlob(filename: string, blob: Blob): void {
  const url = URL.createObjectURL(blob)
  try {
    const anchor = document.createElement('a')
    anchor.href = url
    anchor.download = filename
    document.body.append(anchor)
    anchor.click()
    anchor.remove()
  } finally {
    URL.revokeObjectURL(url)
  }
}
