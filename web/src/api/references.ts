/** The `@` reference RPC face (W6-b, REQ-FR-WEB-W6B-6): `fileReferences.list`
 * and `sessionReferenceResolver.remoteExportCandidates`, fetched in parallel
 * with per-arm degradation.
 *
 * dsh fetches both and turns each failed arm into an empty array
 * (`ui-reference/src/client/index.ts`: `result.ok ? result.value : []`), so
 * one arm's failure never blocks the other. A failure is logged through the
 * caller's sink rather than swallowed silently.
 */

import { ApiError, callApi } from './rpc.ts'
import type { RpcCaller } from '../transport/rpc.ts'
import type { FileReferenceCandidate, SessionReferenceCandidate } from '../components/reference/at-token.ts'

/** One `fileReferences.list` row on the wire (the `kind` word plus the path). */
export interface FileReferenceRow {
  readonly kind: 'file' | 'directory'
  readonly path: string
}

/** One `sessionReferenceResolver.remoteExportCandidates` row on the wire. */
export interface SessionReferenceRow {
  readonly sessionId: string
  readonly label: string
  readonly mention: string
  readonly cwd?: string
  readonly sameWorkspace?: boolean
}

/** The reference face. */
export interface ReferenceApi {
  /** The file candidates for one query (an empty array on failure). */
  listFiles(agentId: string, query: string, signal?: AbortSignal): Promise<readonly FileReferenceCandidate[]>
  /** The session candidates for one query (an empty array on failure). */
  listSessions(agentId: string, query: string, signal?: AbortSignal): Promise<readonly SessionReferenceCandidate[]>
}

/** One degraded-arm report (the caller renders or logs it). */
export interface ReferenceDegradation {
  readonly arm: 'files' | 'sessions'
  readonly message: string
}

/**
 * Compose the reference face.
 * @param rpc - the `/api` caller.
 * @param onDegraded - called when an arm degrades to an empty array; the
 * menu still renders the other arm.
 */
export function createReferenceApi(
  rpc: RpcCaller,
  onDegraded: (report: ReferenceDegradation) => void = () => {},
): ReferenceApi {
  return {
    async listFiles(agentId, query, signal) {
      try {
        const rows = await callApi<readonly FileReferenceRow[]>(rpc, 'fileReferences/list', { agentId, query }, signal)
        return (rows ?? []).flatMap(row =>
          row.kind === 'file' || row.kind === 'directory' ? [{ kind: row.kind, path: row.path }] : [])
      } catch (error) {
        if (isAbort(error)) return []
        onDegraded({ arm: 'files', message: messageOf(error) })
        return []
      }
    },
    async listSessions(agentId, query, signal) {
      try {
        const value = await callApi<{ readonly candidates: readonly SessionReferenceRow[] }>(
          rpc,
          'sessionReferenceResolver/remoteExportCandidates',
          { agentId, query },
          signal,
        )
        return (value.candidates ?? []).map(row => ({
          sessionId: row.sessionId,
          label: row.label,
          mention: row.mention,
          ...(row.cwd === undefined ? {} : { cwd: row.cwd }),
          ...(row.sameWorkspace === undefined ? {} : { sameWorkspace: row.sameWorkspace }),
        }))
      } catch (error) {
        if (isAbort(error)) return []
        onDegraded({ arm: 'sessions', message: messageOf(error) })
        return []
      }
    },
  }
}

/** Whether one rejection is the caller's own abort (never a degradation). */
function isAbort(error: unknown): boolean {
  return error instanceof Error && (error.name === 'AbortError' || error.message.includes('aborted'))
}

function messageOf(error: unknown): string {
  if (error instanceof ApiError) return `${error.code}: ${error.message}`
  return error instanceof Error ? error.message : String(error)
}
