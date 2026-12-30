/**
 * New Session blank-session reuse (dsh `ui-workspace` `createInWorkspace`):
 * the first unstarted, unarchived blank Session in the Workspace's main
 * folder is reused instead of creating a fresh Agent; a requested preset
 * skips blanks that list a different preset.
 */

import type { SessionSummaryRow } from '../api/rpc.ts'
import type { WorkspaceBaseline, WorkspaceView } from '../api/workspace.ts'

/** The inputs for picking a reusable blank Session. */
export interface BlankReuseInput {
  readonly baseline: WorkspaceBaseline
  readonly rows: readonly SessionSummaryRow[]
  readonly workspaceId: string
  readonly agentPreset?: string
}

/**
 * The directory a new Session of the Workspace starts in: the default
 * environment's first resource, or the Workspace row's path while the
 * environment list does not hold it (dsh `mainFolder`).
 */
export function workspaceMainFolder(baseline: WorkspaceBaseline, workspace: WorkspaceView): string {
  const environment = baseline.environments.find(row => row.environmentId === workspace.defaultEnvironmentId)
  return environment?.resources[0]?.path ?? workspace.path
}

/** The preset a Session row's projections list, when it lists one. */
export function listedAgentPreset(row: SessionSummaryRow): string | undefined {
  const value = row.projections?.values.agentPreset
  return typeof value === 'string' ? value : undefined
}

/**
 * Pick the reusable blank Session for one Workspace.
 * @param input - the workspace baseline, session rows in list order, the
 * target Workspace, and the requested preset.
 * @returns the reusable Session id, or undefined when a fresh Agent is needed.
 */
export function reusableBlankSession(input: BlankReuseInput): string | undefined {
  const workspace = input.baseline.items.find(item => item.workspaceId === input.workspaceId)
  if (workspace === undefined) return undefined
  const archived = new Set(input.baseline.archivedSessionIds)
  const start = workspaceMainFolder(input.baseline, workspace)
  for (const row of input.rows) {
    if (row.blank !== true || row.cwd !== start) continue
    if (!workspace.sessionIds.includes(row.sessionId)) continue
    if (archived.has(row.sessionId)) continue
    const listed = listedAgentPreset(row)
    if (input.agentPreset !== undefined && listed !== undefined && listed !== input.agentPreset) continue
    return row.sessionId
  }
  return undefined
}
