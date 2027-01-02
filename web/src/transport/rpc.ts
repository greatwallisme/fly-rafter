/** Browser caller for generic connection unary RPC channels (a line-level
 * transcription of dsh 687f282e `client/connection/src/client/rpc.ts`; the
 * cordis `ClientConnectionRpc` handle type collapses to the local `RpcCaller`
 * interface because fr is a single-project build, not a cordis workspace). */

import { transportError } from '../api/errors.ts'
import { randomUuid } from './uuid.ts'

/** The carrier's client-abort announcement route (document-relative; the
 * server's `/api/rpc-cancel` face, fr-wire `web_server::RPC_CANCEL_PATH`). */
const RPC_CANCEL_ROUTE = 'api/rpc-cancel'

/** `POST api/<channel>/<endpoint>` route slices (the fixture `routeExamples`). */
const CHANNEL_PATTERN = /^\/[A-Za-z0-9._~-]+$/
/** Endpoint segment charset (the fixture `endpointSegmentPattern`). */
const ENDPOINT_SEGMENT_PATTERN = /^[A-Za-z0-9_$.-]+$/

/**
 * Transport this caller posts through; same signature as the global `fetch`.
 * Receives the document-relative route so a carrier resolves it against its own base.
 */
export type RpcFetch = (input: string | URL, init: RequestInit) => Promise<Response>

/** The request envelope four-key shape (fr-wire `JsonRequest`). */
export interface ClientRequest {
  readonly type: 'client-request'
  readonly rpcId: string
  readonly method: string
  readonly payload: unknown
}

/** The structured failure triple (fr-wire `RpcError`). */
export interface RpcFailureError {
  readonly code: string
  readonly message: string
  readonly details: Record<string, unknown>
}

/** The business result carried by one response envelope. */
export type ConnectionRpcResult<T = unknown> =
  | { readonly ok: true, readonly value: T }
  | { readonly ok: false, readonly error: RpcFailureError }

/** One parsed response: the echoed correlation id plus its result. */
export interface ParsedConnectionResponse {
  readonly rpcId: string
  readonly result: ConnectionRpcResult
}

/** Worker-local opener for decoded gateway remote streams (unused by unary call). */
export type RpcStreamOpen = (
  endpoint: string,
  payload: unknown,
  signal: AbortSignal,
  uplink?: AsyncIterable<unknown>,
) => AsyncIterable<unknown>

/** The unary caller face the API layer consumes. */
export interface RpcCaller {
  call(channel: string, endpoint: string, payload: unknown, signal?: AbortSignal): Promise<unknown>
}

/**
 * Create the browser-backed generic RPC caller.
 * @param doFetch - transport override; defaults to the page's global fetch.
 * @returns caller that owns request correlation and response-envelope validation.
 */
export function createWebConnectionRpc(doFetch?: RpcFetch): RpcCaller {
  const send: RpcFetch = doFetch ?? ((input, init) => globalThis.fetch(input, init))
  return {
    async call(channel, endpoint, payload, signal) {
      assertTarget(channel, endpoint)
      const rpcId = randomUuid()
      const message: ClientRequest = {
        type: 'client-request',
        rpcId,
        method: endpoint,
        payload,
      }
      // The channel key is absolute; a page posts the document-relative form, and
      // a carrier that resolves against the host root accepts the same form.
      const route = `${channel}/${endpoint}`.slice(1)
      // The Carrier abort closes the fetch request; a synchronous host call
      // cannot observe the closed socket, so the transport announces the
      // abort on the carrier's cancellation route (`/api/rpc-cancel`) keyed by
      // the envelope's correlation id. Best effort: a failed announcement
      // never masks the caller's abort.
      const announceAbort = (): void => {
        void send(RPC_CANCEL_ROUTE, {
          method: 'POST',
          headers: { 'content-type': 'application/json' },
          body: JSON.stringify({ rpcId }),
        }).catch(() => {})
      }
      signal?.addEventListener('abort', announceAbort, { once: true })
      try {
        const response = await send(
          route,
          {
            method: 'POST',
            headers: { 'content-type': 'application/json' },
            body: JSON.stringify(message),
            ...(signal === undefined ? {} : { signal }),
          },
        )
        if (!response.ok) {
          throw transportError(`transport failure for ${channel}/${endpoint}: HTTP ${String(response.status)}`)
        }
        const mediaType = response.headers.get('content-type')?.split(';', 1)[0]?.trim().toLowerCase()
        const full = mediaType === 'multipart/form-data'
          ? await parseBinaryResponse(response)
          : parseConnectionResponse(await response.json())
        signal?.throwIfAborted()
        if (full.rpcId !== rpcId) {
          throw transportError(`rpcId mismatch for ${endpoint}: sent ${rpcId}, got ${full.rpcId}`)
        }
        return full.result
      } finally {
        signal?.removeEventListener('abort', announceAbort)
      }
    },
  }
}

async function parseBinaryResponse(response: Response): Promise<ParsedConnectionResponse> {
  const body = await response.formData()
  const fields = new Map<string, string | Blob>()
  for (const [name, value] of body) {
    if (fields.has(name)) throw new TypeError('connection: invalid binary response fields')
    fields.set(name, value)
  }
  const metadata = fields.get('metadata')
  fields.delete('metadata')
  if (typeof metadata !== 'string') {
    throw new TypeError('connection: invalid binary response fields')
  }
  const envelope: unknown = JSON.parse(metadata)
  const full = parseConnectionResponse(envelope)
  if (!full.result.ok || !isRecord(envelope) || !Array.isArray(envelope.attachments) || envelope.attachments.length === 0) {
    throw new TypeError('connection: invalid binary response result')
  }
  const root = { value: full.result.value }
  for (const attachment of envelope.attachments) {
    if (!isRecord(attachment) || attachment.codec !== 'bytes' || typeof attachment.part !== 'string'
      || !Array.isArray(attachment.path)) {
      throw new TypeError('connection: invalid binary response attachment')
    }
    const data = fields.get(attachment.part)
    fields.delete(attachment.part)
    if (!(data instanceof Blob)) {
      throw new TypeError('connection: invalid binary response fields')
    }
    let parent: object = root
    let key: string | number = 'value'
    for (const segment of attachment.path) {
      const value: unknown = Reflect.get(parent, key)
      if (typeof value !== 'object' || value === null) {
        throw new TypeError('connection: invalid binary response path')
      }
      if (Array.isArray(value)) {
        if (typeof segment !== 'number' || !Number.isSafeInteger(segment) || segment < 0 || segment >= value.length) {
          throw new TypeError('connection: invalid binary response path')
        }
      } else if (typeof segment !== 'string') {
        throw new TypeError('connection: invalid binary response path')
      }
      if (!Object.hasOwn(value, segment)) throw new TypeError('connection: invalid binary response path')
      parent = value
      key = segment
    }
    if (Reflect.get(parent, key) !== null) throw new TypeError('connection: invalid binary response placeholder')
    Object.defineProperty(parent, key, {
      value: new Uint8Array(await data.arrayBuffer()), enumerable: true, writable: true, configurable: true,
    })
  }
  if (fields.size !== 0) throw new TypeError('connection: invalid binary response fields')
  return {
    rpcId: full.rpcId,
    result: { ok: true, value: root.value },
  }
}

function parseConnectionResponse(value: unknown): ParsedConnectionResponse {
  if (!isRecord(value) || value.type !== 'server-response' || typeof value.rpcId !== 'string') {
    throw new TypeError('connection: invalid server-response envelope')
  }
  const result = value.result
  if (!isRecord(result)) throw new TypeError('connection: invalid server-response result')
  if (result.ok === true) {
    return {
      rpcId: value.rpcId,
      result: { ok: true, value: result.value },
    }
  }
  if (result.ok !== false || !isRecord(result.error)) {
    throw new TypeError('connection: invalid server-response result')
  }
  const error = result.error
  if (typeof error.code !== 'string' || typeof error.message !== 'string' || !isRecord(error.details)) {
    throw new TypeError('connection: invalid server-response failure')
  }
  return {
    rpcId: value.rpcId,
    result: {
      ok: false,
      error: { code: error.code, message: error.message, details: error.details },
    },
  }
}

function isRecord(value: unknown): value is Record<PropertyKey, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function assertTarget(channel: string, endpoint: string): void {
  const segments = endpoint.split('/')
  if (!CHANNEL_PATTERN.test(channel)
    || segments.some(segment =>
      segment === '' || segment === '.' || segment === '..' || !ENDPOINT_SEGMENT_PATTERN.test(segment))) {
    throw transportError(`connection: invalid RPC target ${JSON.stringify(`${channel}/${endpoint}`)}`)
  }
}
