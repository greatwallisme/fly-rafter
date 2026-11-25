/** Shared transport type anchors (the local seams the dsh cordis packages
 * provided: a generation source, host facts, and the unary caller face). */

/** Stable host facts delivered by one established remote event generation. */
export interface ConnectionHostInfo {
  /** Host account home used only to abbreviate displayed filesystem paths. */
  readonly home: string
}

/**
 * One long-lived source defining a connection generation (see `recovery.ts`).
 */
export type ConnectionGenerationSource = (
  signal: AbortSignal,
  ready: (host: ConnectionHostInfo) => void,
) => Promise<void>

/** The unary caller face the transport consumes (`rpc.ts` returns it). */
export interface RpcCaller {
  call(channel: string, endpoint: string, payload: unknown, signal?: AbortSignal): Promise<unknown>
}
