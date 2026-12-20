import { unavailableError } from '../api/errors.ts'
/** Physical socket selection for browser connections (a line-level
 * transcription of dsh 687f282e `client/connection/src/client/socket.ts`,
 * browser-only: fr has no desktop or authenticated Node carrier). */

/** Socket events consumed by the transport client on browser carriers. */
export interface ConnectionWebSocketEventMap {
  readonly open: object
  readonly error: object
  readonly close: object
  readonly message: { readonly data: unknown }
}

/** Text WebSocket operations shared by the browser API and test doubles. */
export interface ConnectionWebSocket {
  /** Standard WebSocket state, from CONNECTING (0) through CLOSED (3). */
  readonly readyState: number
  /** Send one complete text frame. */
  send(data: string): void
  /**
   * Close with a protocol close code and peer-facing reason.
   */
  close(code?: number, reason?: string): void
  /** Register one physical socket event listener. */
  addEventListener<Event extends keyof ConnectionWebSocketEventMap>(
    event: Event,
    listener: (event: ConnectionWebSocketEventMap[Event]) => void,
    options?: { readonly once?: boolean },
  ): void
  /** Remove a previously registered callback. */
  removeEventListener<Event extends keyof ConnectionWebSocketEventMap>(
    event: Event,
    listener: (event: ConnectionWebSocketEventMap[Event]) => void,
  ): void
}

/** Socket factory the mux uses instead of the browser constructor (test doubles inject here). */
export type ConnectionWebSocketFactory = (url: string) => ConnectionWebSocket

/** The fr transport bootstrap key (the dsh `__DSH_TRANSPORT__` brand, renamed for fr). */
interface FrTransportBootstrap {
  readonly __FR_TRANSPORT__?: { readonly streamBaseUrl?: string }
}

/**
 * Resolve a logical channel against the explicit host or the page's document base.
 * @param path - absolute logical channel path.
 * @param factory - socket factory; omission uses the browser WebSocket.
 * @param baseUrl - host base URL, required outside a document.
 * @returns a socket owned by the calling channel.
 */
export function openConnectionWebSocket(
  path: string,
  factory: ConnectionWebSocketFactory = url => new WebSocket(url),
  baseUrl?: string,
): ConnectionWebSocket {
  const globals = globalThis as FrTransportBootstrap
  const base = baseUrl ?? globals.__FR_TRANSPORT__?.streamBaseUrl ?? (typeof document === 'undefined' ? undefined : document.baseURI)
  if (base === undefined) throw unavailableError('connection: WebSocket carrier requires streamBaseUrl outside a document')
  const url = new URL(path.slice(1), base)
  url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:'
  return factory(url.href)
}
