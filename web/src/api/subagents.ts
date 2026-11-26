/** The `subagents` roster client (W5-e-2; the dsh `ui-subagent` face).
 *
 * Two @Remote methods serve the read-only child conversation:
 * `subagents.prompt` continues a live continuable child from the browser and
 * `subagents.interruptByParent` stops it. Both are `lookup:agent` rows on the
 * dsh side, which fr's adapter resolves from the explicit session ids it
 * carries (the browser never sends an object).
 *
 * The catalogue itself rides the `subagentCatalog` projection: one entry per
 * direct child (`{id, createdAt, mode, label?}`), which is the wire value this
 * build now receives from the relay's owner-side view.
 */

import { callApi } from './rpc.ts'
import type { RpcCaller } from '../transport/rpc.ts'

/** One direct-child catalogue entry (the dsh `SubagentCatalogEntry`). */
export interface SubagentCatalogEntry {
  readonly id: string
  /** The child's creation time (milliseconds). */
  readonly createdAt: number
  readonly mode: 'one-shot' | 'continuable' | 'external' | 'unknown'
  /** The durable creation label (always present for a continuable child). */
  readonly label?: string
}

/** The child activity the catalogue is joined against (the dsh
 * `SubagentCatalogRow.activity`). */
export type SubagentActivity = 'running' | 'inactive'

/** One catalogue row joined with its live activity. */
export interface SubagentRow extends SubagentCatalogEntry {
  readonly activity: SubagentActivity
}

/** One continuation request (the dsh `SubagentPromptRequest`). */
export interface SubagentPromptRequest {
  readonly requestId: string
  readonly parentSessionId: string
  readonly childSessionId: string
  readonly mode: 'continuable'
  readonly delivery: 'queue' | 'steer'
  readonly content: readonly unknown[]
  readonly clientTimeZone?: string
}

/** Decodes the catalogue projection value.
 *
 * `undefined` means capability absence (no value has landed) and a malformed
 * payload ALSO answers `undefined`: a damaged row must not be reported as an
 * authoritative empty catalogue, because the lineage would then claim "this
 * session has no children" while the log still lists them. The caller keeps
 * rendering `loading` instead.
 */
export function catalogueOf(value: unknown): readonly SubagentCatalogEntry[] | undefined {
  if (!Array.isArray(value)) return undefined
  const rows: SubagentCatalogEntry[] = []
  for (const entry of value) {
    if (typeof entry !== 'object' || entry === null) return undefined
    const row = entry as Record<string, unknown>
    const id = row.id
    const createdAt = row.createdAt
    const mode = row.mode
    if (typeof id !== 'string' || typeof createdAt !== 'number') return undefined
    if (mode !== 'one-shot' && mode !== 'continuable' && mode !== 'external' && mode !== 'unknown') {
      return undefined
    }
    const label = typeof row.label === 'string' ? row.label : undefined
    rows.push(label === undefined ? { id, createdAt, mode } : { id, createdAt, mode, label })
  }
  return rows
}

/** Joins the catalogue against the session list's running flags (the dsh
 * `activity: statuses.get(id)?.running ?? summaries[id]?.running`). */
export function joinActivity(
  entries: readonly SubagentCatalogEntry[],
  running: (sessionId: string) => boolean | undefined,
): readonly SubagentRow[] {
  return entries.map((entry) => ({
    ...entry,
    activity: running(entry.id) === true ? 'running' : 'inactive',
  }))
}

/** A child's catalogue label, falling back to its id (the dsh `entry.label
 * ?? entry.id`). */
export function rowLabel(entry: { readonly id: string, readonly label?: string }): string {
  return entry.label ?? entry.id
}

/** The `subagents.prompt` call: continue one live continuable child. */
export async function promptSubagent(
  rpc: RpcCaller,
  request: SubagentPromptRequest,
): Promise<{ readonly messageId: string }> {
  return callApi<{ readonly messageId: string }>(rpc, 'subagents/prompt', request)
}

/** The `subagents.interruptByParent` call: stop one continuable child. */
export async function interruptSubagent(
  rpc: RpcCaller,
  childSessionId: string,
  parentSessionId: string,
): Promise<{ readonly accepted: true }> {
  return callApi<{ readonly accepted: true }>(rpc, 'subagents/interruptByParent', {
    childSessionId,
    parentSessionId,
    mode: 'continuable',
  })
}
