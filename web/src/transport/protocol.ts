/** Wire messages for gateway-owned remote streams and event-result RPCs (a
 * line-level transcription of dsh 687f282e `api/gateway/src/stream-protocol.ts`
 * client-side parse faces plus the fr carrier close-code constants from
 * `crates/fr-web-gateway/src/frames.rs`). */

import { validationError } from '../api/errors.ts'
import { isRemoteJsonValue } from './json-value.ts'

/** Exact WebSocket route carrying every remote stream. */
export const REMOTE_STREAM_MUX_PATH = '/api/remote.mux'
/** Gateway-internal logical stream carrying application-selected forwarded events. */
export const REMOTE_EVENT_STREAM_ENDPOINT = '$events'
/** Gateway-internal unary endpoint returning one client remote event outcome. */
export const REMOTE_EVENT_RESULT_ENDPOINT = '$events/result'
/** Empty standard remote payload used to open the forwarded-event stream. */
export const REMOTE_EVENT_STREAM_PAYLOAD = { args: {} } as const

/** The fr-web carrier close code for a binary frame (`frames.rs::CLOSE_BINARY`). */
export const CARRIER_CLOSE_BINARY = 1003
/** The fr-web carrier close reason for a binary frame (`frames.rs::REASON_BINARY`). */
export const CARRIER_REASON_BINARY = 'text messages required'
/** The fr-web carrier close code for a malformed frame (`frames.rs::CLOSE_INVALID`). */
export const CARRIER_CLOSE_INVALID = 1008
/** The fr-web carrier close reason for a malformed frame (`frames.rs::REASON_INVALID`). */
export const CARRIER_REASON_INVALID = 'invalid Remote stream request'

/** One logical stream request sent from the browser. */
export type RemoteStreamClientMessage =
  | {
    readonly type: 'open'
    readonly streamId: string
    readonly endpoint: string
    readonly payload: unknown
  }
  | { readonly type: 'item', readonly streamId: string, readonly value?: unknown }
  | { readonly type: 'end', readonly streamId: string }
  | { readonly type: 'cancel', readonly streamId: string }

/** Carrier-safe failure delivered by the host. */
export interface RemoteStreamFailure {
  readonly code: string
  readonly message: string
  readonly details: Record<string, unknown>
}

/** One logical stream frame sent from the host. The terminal frames
 * (`snapshot`/`output`/`state`/`ack`/`retained`) ride the W4-c attach and
 * retain adapters verbatim (dsh terminal-frames); `item`/`error`/`end`
 * cover every other stream. */
export type RemoteStreamServerMessage =
  | { readonly type: 'item', readonly streamId: string, readonly value?: unknown }
  | { readonly type: 'error', readonly streamId: string, readonly error: RemoteStreamFailure }
  | { readonly type: 'end', readonly streamId: string }
  | { readonly type: 'snapshot', readonly streamId: string, readonly sequence: number, readonly screen: string, readonly info: unknown, readonly writable: boolean }
  | { readonly type: 'output', readonly streamId: string, readonly sequence: number, readonly data: string }
  | { readonly type: 'state', readonly streamId: string, readonly info: unknown, readonly writable: boolean }
  | { readonly type: 'ack', readonly streamId: string, readonly sequence: number, readonly refusal?: 'read-only' | 'not-running' }
  | { readonly type: 'retained', readonly streamId: string }

/**
 * Parse and validate one browser-to-host text message.
 * @param text - complete WebSocket text message.
 * @returns the validated logical-stream request.
 */
export function parseRemoteStreamClientMessage(text: string): RemoteStreamClientMessage {
  return parseMessage(text, (value) => {
    if ((value.type === 'cancel' || value.type === 'end')
      && exactKeys(value, ['type', 'streamId'])
      && validId(value.streamId)) {
      return value as unknown as RemoteStreamClientMessage
    }
    if (value.type === 'item'
      && (exactKeys(value, ['type', 'streamId']) || exactKeys(value, ['type', 'streamId', 'value']))
      && validId(value.streamId)
      && (!Object.hasOwn(value, 'value') || isRemoteJsonValue(value.value))) {
      return value as unknown as RemoteStreamClientMessage
    }
    if (value.type === 'open'
      && exactKeys(value, ['type', 'streamId', 'endpoint', 'payload'])
      && validId(value.streamId)
      && typeof value.endpoint === 'string'
      && value.endpoint.length > 0) {
      return value as unknown as RemoteStreamClientMessage
    }
    throw validationError('api gateway: invalid Remote stream client message')
  })
}

/**
 * Parse and validate one host-to-browser text message.
 * @param text - complete WebSocket text message.
 * @returns the validated logical-stream frame.
 */
export function parseRemoteStreamServerMessage(text: string): RemoteStreamServerMessage {
  return parseMessage(text, (value) => {
    if (value.type === 'item'
      && (exactKeys(value, ['type', 'streamId']) || exactKeys(value, ['type', 'streamId', 'value']))
      && validId(value.streamId)) {
      return value as unknown as RemoteStreamServerMessage
    }
    if (value.type === 'end' && exactKeys(value, ['type', 'streamId']) && validId(value.streamId)) {
      return value as unknown as RemoteStreamServerMessage
    }
    if (value.type === 'error'
      && exactKeys(value, ['type', 'streamId', 'error'])
      && validId(value.streamId)
      && isRecord(value.error)
      && exactKeys(value.error, ['code', 'message', 'details'])
      && typeof value.error.code === 'string'
      && typeof value.error.message === 'string'
      && isRecord(value.error.details)) {
      return value as unknown as RemoteStreamServerMessage
    }
    // The W4-c terminal frames (the attach/retain adapters' wire; the
    // `info`/`writable` fields are the dsh `WebTerminalInfo` view — the
    // terminal page re-validates what it consumes).
    if ((value.type === 'snapshot' || value.type === 'state')
      && validId(value.streamId)
      && typeof value.sequence === 'number'
      && typeof value.screen === 'string'
      && typeof value.writable === 'boolean') {
      return value as unknown as RemoteStreamServerMessage
    }
    if (value.type === 'output' && validId(value.streamId) && typeof value.sequence === 'number' && typeof value.data === 'string') {
      return value as unknown as RemoteStreamServerMessage
    }
    if (value.type === 'ack' && validId(value.streamId) && typeof value.sequence === 'number') {
      return value as unknown as RemoteStreamServerMessage
    }
    if (value.type === 'retained' && validId(value.streamId)) {
      return value as unknown as RemoteStreamServerMessage
    }
    throw validationError('api gateway: invalid Remote stream server message')
  })
}

function parseMessage<T>(text: string, validate: (value: Record<string, unknown>) => T): T {
  let decoded: unknown
  try {
    decoded = JSON.parse(text) as unknown
  } catch (cause) {
    throw validationError('api gateway: Remote stream message is not JSON', cause)
  }
  if (!isRecord(decoded)) throw validationError('api gateway: Remote stream message must be an object')
  return validate(decoded)
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object'
    && value !== null
    && !Array.isArray(value)
}

function exactKeys(value: Record<string, unknown>, expected: readonly string[]): boolean {
  const keys = Reflect.ownKeys(value)
  return keys.length === expected.length && expected.every(key => Object.hasOwn(value, key))
}

function validId(value: unknown): value is string {
  return typeof value === 'string' && value.length > 0
}
