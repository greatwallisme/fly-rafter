/** The session stream consumption face over the W1-e-2 mux client (W1-e-3).
 *
 * `follow` and `control` are mux logical streams: `open(endpoint, payload)`
 * yields wire values until the host ends or fails the stream. The opening
 * snapshot carries the initial history page (dsh `SessionHistoryController.
 * follow` paginates server-side to the cursor), so the timeline assembles
 * from the snapshot first and then appends live frames; `hasMore` drives a
 * `session.page` walk toward earlier records (the dsh `ui-plan plan-resource`
 * precedent). A terminal frame ends only this consumption loop — the `$events`
 * generation is the sole connection-liveness source, so a business stream's
 * end never reconnects the page.
 */

import { validationError } from './errors.ts'
import {
  type RemoteStreamMuxClient,
} from '../transport/index.ts'
import { callApi, sessionAddress, type SessionAddress, type SessionPageValue } from './rpc.ts'
import type { RpcCaller } from '../transport/index.ts'

/** One durable session event exactly as the log stores it (the `event` field
 * of a snapshot record or live `event` frame; unknown types retained verbatim). */
export interface SessionEventLike {
  readonly seq: number
  readonly time: number
  readonly type: string
  readonly [field: string]: unknown
}

/** One snapshot record: `{type:'event', event}` (the dsh `pageRecords` shape). */
export interface SessionRecordLike {
  readonly type: 'event'
  readonly event: SessionEventLike
}

/** The opening snapshot frame (dsh `SessionFollowFrame['snapshot']`). */
export interface FollowSnapshot {
  readonly type: 'snapshot'
  readonly header: Record<string, unknown>
  readonly cursor: number
  readonly records: readonly SessionRecordLike[]
  readonly hasMore: boolean
  readonly projections: { readonly asOfSeq: number, readonly values: Record<string, unknown> }
  readonly assistantStream?: Record<string, unknown>
  /** The latest `request/header` before the window (fr extension): a
   * windowed snapshot can start mid-session and omit the initial header,
   * so the trajectory schema map seeds from this event. */
  readonly requestHeader?: SessionEventLike
}

/** A live durable event frame. */
export interface FollowEventFrame {
  readonly type: 'event'
  readonly event: SessionEventLike
}

/** One assistant stream frame (start/chunk/end, gateway wire shapes). */
export interface AssistantStreamFrame {
  readonly type: 'start' | 'chunk' | 'end'
  readonly [field: string]: unknown
}

/** A live assistant frame. */
export interface FollowAssistantFrame {
  readonly type: 'assistant-stream'
  readonly frame: AssistantStreamFrame
}

/** Every frame one `session.follow` stream yields. */
export type FollowFrame = FollowSnapshot | FollowEventFrame | FollowAssistantFrame

/** The `session.control` opening baseline frame. */
export interface ControlBaseline {
  readonly type: 'baseline'
  readonly value: { readonly projections: Record<string, ControlProjectionBlock> }
}

/** One per-session projection block. */
export interface ControlProjectionBlock {
  readonly asOfSeq: number
  readonly values: Record<string, unknown>
}

/** A projection replacement frame. */
export interface ControlProjectionFrame {
  readonly type: 'projection'
  readonly sessionId: string
  readonly key: string
  readonly value: unknown
  readonly seq: number
}

/** Every frame one `session.control` stream yields. */
export type ControlFrame = ControlBaseline | ControlProjectionFrame

/** Extract the snapshot from the opening mux value (the exact-key gate). */
export function parseFollowSnapshot(value: unknown): FollowSnapshot {
  if (typeof value !== 'object' || value === null) {
    throw validationError('session follow: the opening frame is not an object')
  }
  const frame = value as Record<string, unknown>
  if (frame.type !== 'snapshot'
    || typeof frame.cursor !== 'number'
    || !Array.isArray(frame.records)
    || typeof frame.hasMore !== 'boolean'
    || typeof frame.projections !== 'object'
    || frame.projections === null
    || typeof frame.header !== 'object'
    || frame.header === null) {
    throw validationError('session follow: invalid snapshot frame')
  }
  const projections = frame.projections as Record<string, unknown>
  if (typeof projections.asOfSeq !== 'number' || typeof projections.values !== 'object' || projections.values === null) {
    throw validationError('session follow: invalid snapshot projections block')
  }
  if (frame.requestHeader !== undefined
    && (typeof frame.requestHeader !== 'object' || frame.requestHeader === null)) {
    throw validationError('session follow: invalid snapshot request header')
  }
  return frame as unknown as FollowSnapshot
}

/** Classify one live mux value as an event or assistant-stream frame. */
export function parseFollowFrame(value: unknown): FollowEventFrame | FollowAssistantFrame {
  if (typeof value !== 'object' || value === null) {
    throw validationError('session follow: invalid frame')
  }
  const frame = value as Record<string, unknown>
  if (frame.type === 'event'
    && typeof frame.event === 'object'
    && frame.event !== null) {
    return frame as unknown as FollowEventFrame
  }
  if (frame.type === 'assistant-stream'
    && typeof frame.frame === 'object'
    && frame.frame !== null) {
    const assistant = frame as unknown as FollowAssistantFrame
    const kind = assistant.frame.type
    if (kind !== 'start' && kind !== 'chunk' && kind !== 'end') {
      throw validationError('session follow: invalid assistant-stream frame kind')
    }
    return assistant
  }
  throw validationError('session follow: unknown frame type')
}

/** Extract the control baseline from the opening mux value. */
export function parseControlBaseline(value: unknown): ControlBaseline {
  if (typeof value !== 'object' || value === null) {
    throw validationError('session control: the opening frame is not an object')
  }
  const frame = value as Record<string, unknown>
  if (frame.type !== 'baseline'
    || typeof frame.value !== 'object'
    || frame.value === null) {
    throw validationError('session control: invalid baseline frame')
  }
  const value_ = frame.value as Record<string, unknown>
  if (typeof value_.projections !== 'object' || value_.projections === null) {
    throw validationError('session control: invalid baseline projections block')
  }
  return frame as unknown as ControlBaseline
}

/** Extract one projection replacement frame. */
export function parseControlFrame(value: unknown): ControlProjectionFrame {
  if (typeof value !== 'object' || value === null) {
    throw validationError('session control: invalid frame')
  }
  const frame = value as Record<string, unknown>
  if (frame.type !== 'projection'
    || typeof frame.sessionId !== 'string'
    || typeof frame.key !== 'string'
    || typeof frame.seq !== 'number') {
    throw validationError('session control: invalid projection frame')
  }
  return frame as unknown as ControlProjectionFrame
}

/** One ranked session-search hit (dsh `SessionSearchItem`). */
export interface SearchStreamItem {
  readonly sessionId: string
  readonly title?: string
  readonly field: string
  readonly snippet: string
  readonly highlights: readonly { readonly start: number, readonly end: number }[]
}

/** One frame of the streamed session search (dsh `SessionSearchFrame`). */
export type SearchStreamFrame =
  | { readonly type: 'matches', readonly items: readonly SearchStreamItem[] }
  | {
    readonly type: 'done'
    readonly hasMore: boolean
    readonly available: boolean
    readonly complete: boolean
    readonly progress?: { readonly state: string }
  }

/** The streamed session-search request (dsh `SessionSearchStreamRequest`). */
export interface SearchStreamRequest {
  readonly query: string
  readonly archived?: 'exclude' | 'include' | 'only'
  readonly expanded?: boolean
  readonly seen?: readonly string[]
  readonly continuation?: boolean
}

/** The follow request payload (dsh `SessionFollowRequest`). */
export interface FollowRequest {
  readonly address: SessionAddress
  readonly maxMessages?: number
  readonly turnWindow?: { readonly minMessages: number, readonly minTurns: number }
  readonly assistantStream?: boolean
}

/** The standing history page options (dsh session-controller client
 * `HISTORY_PAGE_OPTIONS`): every history window — the follow snapshot and
 * each older `session.page` alike — carries at least 50 messages and two
 * `turn/start` boundaries, capped at 500 messages. Without it the backend
 * serves its bare fallback (50 messages, no turn alignment), which lands
 * `beforeSeq` mid-turn and loses the round's `turn/start` context. */
export const HISTORY_PAGE_OPTIONS = {
  maxMessages: 500,
  turnWindow: { minMessages: 50, minTurns: 2 },
} as const

/** The stream faces the timeline composes. */
export interface SessionStreams {
  /**
   * Open `session.follow` and yield parsed frames. Terminal locally: the
   * generator ends on the host's `end`, and raises `RemoteStreamTerminalError`
   * on the host's `error` frame or any malformed frame — the timeline renders
   * the terminal state and never reconnects from here.
   */
  follow(request: FollowRequest, signal: AbortSignal): AsyncGenerator<FollowFrame, void, void>
  /** Open `session.control` and yield parsed frames (same local terminal rules). */
  control(signal: AbortSignal): AsyncGenerator<ControlFrame, void, void>
  /** Open `session.searchStream` and yield its `matches`/`done` frames. */
  searchStream(request: SearchStreamRequest, signal: AbortSignal): AsyncGenerator<SearchStreamFrame, void, void>
  /** `session.page` over the RPC face (the earlier-history walk). */
  page(args: {
    address: SessionAddress
    throughSeq: number
    beforeSeq?: number
    maxMessages?: number
    turnWindow?: { readonly minMessages: number, readonly minTurns: number }
  }, signal?: AbortSignal): Promise<SessionPageValue>
}

/** Compose the stream faces over the mux client and the RPC caller. */
export function createSessionStreams(mux: RemoteStreamMuxClient, rpc: RpcCaller): SessionStreams {
  return {
    async *follow(request, signal) {
      for await (const value of mux.open('session/follow', { args: request }, signal)) {
        if (typeof value === 'object' && value !== null && (value as Record<string, unknown>).type === 'snapshot') {
          yield parseFollowSnapshot(value)
          continue
        }
        yield parseFollowFrame(value)
      }
    },
    async *control(signal) {
      for await (const value of mux.open('session/control', { args: {} }, signal)) {
        if (typeof value === 'object' && value !== null && (value as Record<string, unknown>).type === 'baseline') {
          yield parseControlBaseline(value)
          continue
        }
        yield parseControlFrame(value)
      }
    },
    async *searchStream(request, signal) {
      for await (const value of mux.open('session/searchStream', { args: request }, signal)) {
        yield parseSearchStreamFrame(value)
      }
    },
    page: (args, signal) => callApi<SessionPageValue>(rpc, 'session/events', args, signal),
  }
}

/** Validates one `session.searchStream` frame. */
export function parseSearchStreamFrame(value: unknown): SearchStreamFrame {
  if (typeof value !== 'object' || value === null) {
    throw validationError('session search: invalid frame')
  }
  const frame = value as Record<string, unknown>
  if (frame.type === 'matches' && Array.isArray(frame.items)) {
    return frame as unknown as SearchStreamFrame
  }
  if (frame.type === 'done'
    && typeof frame.hasMore === 'boolean'
    && typeof frame.available === 'boolean'
    && typeof frame.complete === 'boolean') {
    return frame as unknown as SearchStreamFrame
  }
  throw validationError('session search: unknown frame type')
}

/** The session address helper re-exported for the timeline composer. */
export { sessionAddress }
