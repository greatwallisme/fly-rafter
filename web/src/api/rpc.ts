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
  readonly parentSessionId?: string
  readonly origin?: 'subagent'
  readonly cwd?: string
}

/** The `session.list` reply. */
export interface SessionListValue {
  readonly items: readonly SessionSummaryRow[]
}

/** One durable session address (the dsh `SessionAddress`). */
export type SessionAddress = { readonly kind: 'session', readonly sessionId: string }

/** The address document one session-scoped call carries. */
export function sessionAddress(sessionId: string): SessionAddress {
  return { kind: 'session', sessionId }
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
  /** `session.create`: open a session; the reply carries the identity. */
  create(args: { cwd?: string, sessionId?: string }, signal?: AbortSignal): Promise<Record<string, unknown>>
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
  /** `session.search`: content search (this build mounts search-disabled). */
  search(args: { query: string }, signal?: AbortSignal): Promise<unknown>
}

/** Compose the session API over one caller. */
export function createSessionApi(rpc: RpcCaller): SessionApi {
  return {
    list: (signal) => callApi<SessionListValue>(rpc, 'session/list', {}, signal),
    create: (args, signal) => callApi(rpc, 'session/create', args, signal),
    page: (args, signal) => callApi<SessionPageValue>(rpc, 'session/page', args, signal),
    prompt: (request, signal) => callApi<SessionPromptValue>(rpc, 'session/prompt', request, signal),
    cancel: (args, signal) => callApi(rpc, 'session/cancel', args, signal),
    search: (args, signal) => callApi(rpc, 'session/search', args, signal),
  }
}
