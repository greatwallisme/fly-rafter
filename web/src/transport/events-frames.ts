/** Client-side frame types for the `$events` logical stream (the transport-side
 * mirror of dsh 687f282e `stream-protocol.ts` `RemoteEventDownlinkFrame` and
 * `RemoteEventResult`; the parse faces live in `events.ts`, the fr gateway
 * mirror lives in `crates/fr-web-gateway/src/events.rs`). */

/** Opening item that binds later HTTP results to this active event stream. */
export interface RemoteEventReadyFrame {
  readonly type: 'ready'
  readonly clientId: string
  /** Stable host facts attached to this connection generation. */
  readonly host: { readonly home: string }
}

/** One host notification delivered to a client generation. */
export interface RemoteEventEmitFrame {
  readonly type: 'emit'
  readonly event: string
  readonly args: readonly unknown[]
}

/** One pending agent-scoped waterfall delivered to a client generation. */
export interface RemoteEventInvocationFrame {
  readonly type: 'waterfall'
  readonly event: string
  readonly eventId: string
  readonly agentId: string
  readonly request: Readonly<Record<string, unknown>>
}

/** Cancellation of a pending waterfall previously delivered under the same id. */
export interface RemoteEventCancellationFrame {
  readonly type: 'cancel'
  readonly eventId: string
}

/** Every item carried by the gateway-internal forwarded-event stream. */
export type RemoteEventDownlinkFrame =
  | RemoteEventReadyFrame
  | RemoteEventEmitFrame
  | RemoteEventInvocationFrame
  | RemoteEventCancellationFrame
