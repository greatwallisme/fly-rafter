/** The host-authoritative Session reading-status face (dsh 0.4
 * `ui-session-status`): in-memory completion/read records behind the
 * `sessionStatus` namespace. `follow` opens with a baseline that replaces the
 * client table, then carries whole-record changes. */

import { callApi } from './rpc.ts'
import type { RpcCaller } from '../transport/rpc.ts'
import type { RemoteStreamMuxClient } from '../transport/index.ts'
import { validationError } from './errors.ts'

/** One Session's reading state (dsh `SessionReadState`). */
export interface SessionReadState {
  readonly sessionId: string
  readonly completedTurn: number
  readonly failed: boolean
  readonly readTurn: number
  readonly manualUnread: boolean
}

/** One explicit mark or automatic acknowledgement (dsh `SessionReadAction`). */
export type SessionReadAction =
  | { readonly type: 'unread' }
  | { readonly type: 'read' | 'acknowledge', readonly throughTurn: number }

/** One `sessionStatus/follow` frame (dsh `SessionReadFrame`). */
export type SessionReadFrame =
  | { readonly type: 'baseline', readonly items: readonly SessionReadState[] }
  | { readonly type: 'changed', readonly state: SessionReadState }

/** Validates one follow frame (the exact-key gate). */
export function parseSessionReadFrame(value: unknown): SessionReadFrame {
  if (typeof value !== 'object' || value === null) {
    throw validationError('session status: invalid frame')
  }
  const frame = value as Record<string, unknown>
  if (frame.type === 'baseline' && Array.isArray(frame.items)) {
    for (const item of frame.items) assertReadState(item)
    return frame as unknown as SessionReadFrame
  }
  if (frame.type === 'changed') {
    assertReadState(frame.state)
    return frame as unknown as SessionReadFrame
  }
  throw validationError('session status: unknown frame type')
}

function assertReadState(value: unknown): asserts value is SessionReadState {
  if (typeof value !== 'object' || value === null) {
    throw validationError('session status: invalid state')
  }
  const state = value as Record<string, unknown>
  if (typeof state.sessionId !== 'string'
    || typeof state.completedTurn !== 'number'
    || typeof state.failed !== 'boolean'
    || typeof state.readTurn !== 'number'
    || typeof state.manualUnread !== 'boolean') {
    throw validationError('session status: invalid state fields')
  }
}

/** Marks one Session read/unread or acknowledges its completed turn. */
export async function sessionStatusMark(
  rpc: RpcCaller,
  sessionId: string,
  action: SessionReadAction,
  signal?: AbortSignal,
): Promise<void> {
  await callApi<unknown>(rpc, 'sessionStatus/mark', { sessionId, action }, signal)
}

/** The session reading-status face the web client composes. */
export interface SessionStatusApi {
  mark(sessionId: string, action: SessionReadAction, signal?: AbortSignal): Promise<void>
  follow(signal: AbortSignal): AsyncGenerator<SessionReadFrame, void, void>
}

/** Composes the unary mark and the mux follow stream. */
export function createSessionStatusApi(rpc: RpcCaller, mux: RemoteStreamMuxClient): SessionStatusApi {
  return {
    mark: (sessionId, action, signal) => sessionStatusMark(rpc, sessionId, action, signal),
    async *follow(signal) {
      for await (const value of mux.open('sessionStatus/follow', { args: {} }, signal)) {
        yield parseSessionReadFrame(value)
      }
    },
  }
}
