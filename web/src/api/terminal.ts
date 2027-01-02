// Rust guideline compliant 2026-11-26
/** The terminal api surface (W4-c; appendix v3 §8.5 row 3).
 *
 * The eight `@Remote` faces compose the transport `rpc.call('/api', …)`
 * with the dsh `{args}` wrapper; the value shapes are the dsh
 * `WebTerminalInfo`/`TerminalEnvironment`/`TerminalShell` unions
 * verbatim. Refusals raise `ApiError` with the dsh code words
 * (`terminal/unavailable`, `terminal/limit-reached`); a failed call
 * never fabricates a terminal row. The two streams ride the mux with
 * the adapter-poll tail: the opening frame arrives with the open, the
 * increments arrive through the gateway's poll of the adapter tail.
 */

import { callApi } from './rpc.ts'
import type { RpcCaller } from '../transport/rpc.ts'

/** One verified shell profile (the dsh `TerminalShell`). */
export interface TerminalShell {
  readonly path: string
  readonly args: readonly string[]
  readonly name: string
}

/** One terminal's published metadata (the dsh `WebTerminalInfo`). */
export interface WebTerminalInfo {
  readonly id: string
  readonly title: string
  readonly shell: TerminalShell
  readonly cwd: string
  readonly cols: number
  readonly rows: number
  readonly state: 'running' | 'exited' | 'failed'
  readonly exitCode: number | null
  readonly error?: string
  readonly origin?: 'user' | 'agent'
  readonly control?: 'user' | 'agent'
  readonly agentReleased?: boolean
  readonly sandboxMode?: 'read-only' | 'workspace-write' | 'danger-full-access'
}

/** Result of a hand-back request (the dsh `TerminalHandBackOutcome`). */
export type TerminalHandBackOutcome = 'returned' | 'needs-confirmation' | 'unavailable'

/** Return input control of an Agent terminal to its Agent. */
export function terminalHandBack(
  rpc: RpcCaller,
  agentId: string,
  id: string,
  confirmed: boolean,
): Promise<TerminalHandBackOutcome> {
  return callApi<{ outcome: TerminalHandBackOutcome }>(rpc, 'terminal/handBack', {
    agentId,
    id,
    confirmed,
  }).then((reply) => reply.outcome)
}

/** The environment read (the dsh `TerminalEnvironment`); the limits
 * ride the deployment constants the server answers with. */
export interface TerminalEnvironment {
  readonly cwd: string
  readonly maxInputBytes: number
  readonly maxBufferedBytes: number
  readonly maxCols: number
  readonly maxRows: number
  readonly scrollback: number
}

/** The create request (the dsh shape: a caller-generated identity, the
 * initial dimensions, and the optional discovered shell path). */
export interface TerminalCreateRequest {
  readonly id: string
  readonly cols: number
  readonly rows: number
  readonly shellPath?: string
}

/** Reads the session's working directory and the deployment limits. */
export function terminalEnvironment(
  rpc: RpcCaller,
  agentId: string,
): Promise<TerminalEnvironment> {
  return callApi(rpc, 'terminal/environment', { agentId })
}

/** Lists the verified shell candidates (default first, kind
 * deduplicated). */
export function terminalShells(rpc: RpcCaller, agentId: string): Promise<readonly TerminalShell[]> {
  return callApi<{ shells: readonly TerminalShell[] }>(rpc, 'terminal/shells', { agentId })
    .then((reply) => reply.shells)
}

/** Lists the retained terminals without activating the session. */
export function terminalList(rpc: RpcCaller, sessionId: string): Promise<readonly WebTerminalInfo[]> {
  return callApi<{ terminals: readonly WebTerminalInfo[] }>(rpc, 'terminal/list', { sessionId })
    .then((reply) => reply.terminals)
}

/** Allocates one terminal for a caller-generated identity. */
export function terminalCreate(
  rpc: RpcCaller,
  agentId: string,
  request: TerminalCreateRequest,
): Promise<WebTerminalInfo> {
  return callApi<{ terminal: WebTerminalInfo }>(rpc, 'terminal/create', { agentId, request })
    .then((reply) => reply.terminal)
}

/** Renames one terminal (1-120 characters after trim). */
export function terminalRename(
  rpc: RpcCaller,
  agentId: string,
  id: string,
  title: string,
): Promise<void> {
  return callApi(rpc, 'terminal/rename', { agentId, id, title })
}

/** Closes one identity permanently; repeated closes succeed. */
export function terminalClose(rpc: RpcCaller, agentId: string, id: string): Promise<void> {
  return callApi(rpc, 'terminal/close', { agentId, id })
}

/** The input commands the browser sends over the attach stream's
 * uplink (the dsh `TerminalInput` union). */
export type TerminalInput =
  | { readonly type: 'write', readonly sequence: number, readonly data: string, readonly typed?: boolean }
  | { readonly type: 'resize', readonly sequence: number, readonly cols: number, readonly rows: number }

/** One attach/retain stream frame (the dsh `TerminalFrame` +
 * `TerminalRetentionFrame` unions). */
export type TerminalFrame =
  | { readonly type: 'snapshot', readonly sequence: number, readonly screen: string, readonly info: WebTerminalInfo, readonly writable: boolean }
  | { readonly type: 'output', readonly sequence: number, readonly data: string }
  | { readonly type: 'state', readonly info: WebTerminalInfo, readonly writable: boolean }
  | { readonly type: 'ack', readonly sequence: number, readonly refusal?: 'read-only' | 'not-running' }
  | { readonly type: 'retained' }

/** The mux open face the terminal streams ride (injected so tests
 * script frames). */
export interface TerminalStreams {
  openTerminalStream(
    endpoint: 'terminal/retain' | 'terminal/attach',
    args: Record<string, unknown>,
    signal: AbortSignal,
    uplink?: AsyncIterable<TerminalInput>,
  ): AsyncIterable<TerminalFrame>
  /** Watches one Session's whole roster (the dsh `terminal/watch`
   * stream: the current roster first, then a fresh whole roster after
   * creation, removal or any published state change). */
  openTerminalWatch?(
    sessionId: string,
    signal: AbortSignal,
  ): AsyncIterable<readonly WebTerminalInfo[]>
}

/** Consumes one attach generation: the opening snapshot first, then
 * the polled output/state/ack frames until the carrier cancels or the
 * process exits. The caller re-runs the loop on connection flip (the
 * session timeline judgment). */
export async function runTerminalAttach(
  streams: TerminalStreams,
  agentId: string,
  id: string,
  signal: AbortSignal,
  uplink: AsyncIterable<TerminalInput>,
  onFrame: (frame: TerminalFrame) => void,
): Promise<void> {
  for await (const frame of streams.openTerminalStream('terminal/attach', { agentId, id }, signal, uplink)) {
    onFrame(frame)
  }
}
