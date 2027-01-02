/** The workspace api surface (W4-a; appendix v3 §11.3 rows 429-444).
 *
 * Unary calls compose the transport `rpc.call('/api', …)` with the dsh
 * `{args}` wrapper; the follow stream rides the mux with the adapter-poll
 * tail (the 2026-11-26 ruling): the opening baseline arrives with the open,
 * the increments arrive through the gateway's poll of the adapter tail.
 * Errors raise `ApiError` verbatim — a failed call never fabricates a
 * workspace row or a file preview.
 */

import type { RpcCaller } from '../transport/rpc.ts'

/** One workspace projection (the dsh `WorkspaceView` shape). */
export interface WorkspaceView {
  readonly workspaceId: string
  readonly defaultEnvironmentId: string
  readonly path: string
  readonly title: string
  readonly sessionIds: readonly string[]
  readonly createdAt: string
  readonly updatedAt: string
}

/** One environment resource (the dsh `DirectoryResource`: a directory is the
 * only kind). */
export interface EnvironmentResource {
  readonly kind: 'dir'
  readonly path: string
}

/** One saved environment (the dsh `EnvironmentView`). */
export interface EnvironmentView {
  readonly environmentId: string
  readonly resources: readonly EnvironmentResource[]
  readonly createdAt: string
  readonly updatedAt: string
}

/** The complete reconnect baseline (the dsh `WorkspaceBaseline`). */
export interface WorkspaceBaseline {
  readonly items: readonly WorkspaceView[]
  readonly environments: readonly EnvironmentView[]
  readonly archivedSessionIds: readonly string[]
  readonly pinnedSessionIds: readonly string[]
}

/** One workspace follow increment (the dsh `WorkspaceFollowIncrement`). */
export type WorkspaceFollowIncrement =
  | { readonly type: 'replace'; readonly value: WorkspaceBaseline }
  | { readonly type: 'upsert'; readonly workspace: WorkspaceView }
  | { readonly type: 'remove'; readonly workspaceId: string }
  | { readonly type: 'order'; readonly workspaceIds: readonly string[] }
  | { readonly type: 'archived'; readonly archivedSessionIds: readonly string[] }
  | { readonly type: 'pinned'; readonly pinnedSessionIds: readonly string[] }
  | { readonly type: 'environment'; readonly environment: EnvironmentView }
  | { readonly type: 'environmentRemoved'; readonly environmentId: string }

/** One directory child (the dsh `WorkspaceDirectoryEntry`). */
export interface WorkspaceDirectoryEntry {
  readonly name: string
  readonly type: 'file' | 'directory' | 'other'
  readonly size?: number
}

/** One directory listing (the dsh `WorkspaceDirectoryListing`). */
export interface WorkspaceDirectoryListing {
  readonly path: string
  readonly entries: readonly WorkspaceDirectoryEntry[]
  readonly truncated: boolean
}

/** One text page (the dsh `WorkspaceFileText`). */
export interface WorkspaceFileText {
  readonly absolutePath: string
  readonly version: string
  readonly bytes?: number
  readonly offset: number
  readonly text: string
  readonly lines: number
  readonly eof: boolean
}

/** One byte page (the dsh `WorkspaceFileBytes`: `data` is base64 of the
 * window `[offset, eof)`). */
export interface WorkspaceFileBytes {
  readonly absolutePath: string
  readonly version: string
  readonly bytes?: number
  readonly offset: number
  readonly data: string
  readonly eof: boolean
}

/** The unary call helper (the `{args}` wire wrapper; failures raise). */
async function call(
  rpc: RpcCaller,
  method: string,
  args: Record<string, unknown>,
  signal?: AbortSignal,
): Promise<unknown> {
  const raw: unknown = await rpc.call('/api', method, { args }, signal)
  const shape = raw as {
    ok?: boolean
    value?: unknown
    error?: { code?: string, message?: string, details?: Record<string, unknown> }
  }
  if (shape.ok !== true) {
    const code = typeof shape.error?.code === 'string' ? shape.error.code : 'gateway/internal'
    const message = typeof shape.error?.message === 'string'
      ? shape.error.message
      : 'the workspace call failed'
    throw Object.assign(new Error(message), { code, name: 'ApiError' })
  }
  return shape.value
}

/** Creates or idempotently resolves one workspace over a directory. */
export async function workspaceCreate(
  rpc: RpcCaller,
  path: string,
): Promise<{ workspace: WorkspaceView, created: boolean }> {
  const value = await call(rpc, 'workspace/create', { path }) as {
    workspace: WorkspaceView
    created: boolean
  }
  return value
}

/** Renames one workspace (the dsh `workspace.rename`). */
export async function workspaceRename(
  rpc: RpcCaller,
  workspaceId: string,
  title: string,
): Promise<{ workspace: WorkspaceView }> {
  return await call(rpc, 'workspace/rename', { workspaceId, title }) as {
    workspace: WorkspaceView
  }
}

/** Deletes one workspace registration (the dsh `workspace.delete`). */
export async function workspaceDelete(
  rpc: RpcCaller,
  workspaceId: string,
): Promise<{ deleted: boolean }> {
  return await call(rpc, 'workspace/delete', { workspaceId }) as { deleted: boolean }
}

/** Replaces one saved environment's resource list (the dsh 0.4
 * `workspace.updateEnvironment`). */
export async function workspaceUpdateEnvironment(
  rpc: RpcCaller,
  environmentId: string,
  resources: readonly EnvironmentResource[],
): Promise<{ environment: EnvironmentView }> {
  return await call(rpc, 'workspace/updateEnvironment', {
    environmentId,
    resources,
  }) as { environment: EnvironmentView }
}

/** Reports which resources are unavailable on this Host now (the dsh 0.4
 * `workspace.checkResources`). */
export async function workspaceCheckResources(
  rpc: RpcCaller,
  resources: readonly EnvironmentResource[],
): Promise<{ unavailable: readonly EnvironmentResource[] }> {
  return await call(rpc, 'workspace/checkResources', { resources }) as {
    unavailable: readonly EnvironmentResource[]
  }
}

/** Reads the complete workspace baseline (the follow opening frame twin). */
export async function workspaceBaseline(rpc: RpcCaller): Promise<WorkspaceBaseline> {
  return await call(rpc, 'workspace/baseline', {}) as WorkspaceBaseline
}

/** File or directory coordinates on the local filesystem or an execution
 * host (the dsh 0.4 `WorkspaceLocation`). */
export interface WorkspaceLocation {
  readonly hostId?: string
  readonly path: string
}

/** Reads one workspace text page (the file pane's preview face). */
export async function workspaceFileRead(
  rpc: RpcCaller,
  sessionId: string,
  path: string,
  range?: { offset?: number, limit?: number },
): Promise<WorkspaceFileText> {
  const value = await call(rpc, 'workspaceFiles/read', {
    workspaceFileScopeId: sessionId,
    location: { path },
    ...(range === undefined ? {} : { range }),
  }) as WorkspaceFileText
  return value
}

/** Reads one workspace byte page (the image/document preview face; `data`
 * is base64 of the window `[offset, eof)`). */
export async function workspaceFileReadBytes(
  rpc: RpcCaller,
  sessionId: string,
  path: string,
  range?: { offset?: number, limit?: number },
): Promise<WorkspaceFileBytes> {
  const value = await call(rpc, 'workspaceFiles/readBytes', {
    workspaceFileScopeId: sessionId,
    location: { path },
    ...(range === undefined ? {} : { options: { range } }),
  }) as WorkspaceFileBytes
  return value
}

/** Lists one workspace directory (the file tree's listing face). */
export async function workspaceFileList(
  rpc: RpcCaller,
  sessionId: string,
  path: string,
): Promise<WorkspaceDirectoryListing> {
  const value = await call(rpc, 'workspaceFiles/list', {
    workspaceFileScopeId: sessionId,
    location: { path },
  }) as WorkspaceDirectoryListing
  return value
}

/** One workspace search request (the dsh `WorkspaceFileSearchRequest`):
 * a case-insensitive substring over entry names, or over `/`-joined paths
 * relative to the searched directory when the query contains `/`. */
export interface WorkspaceFileSearchRequest {
  readonly query: string
  readonly excludedPaths: readonly string[]
  readonly includeHidden: boolean
  readonly respectGitignore: boolean
}

/** One workspace search match (the dsh `WorkspaceFileSearchMatch`). */
export interface WorkspaceFileSearchMatch {
  readonly path: string
  readonly type: 'file' | 'directory' | 'other'
}

/** One workspace search result (the dsh `WorkspaceFileSearchResult`). */
export interface WorkspaceFileSearchResult {
  readonly matches: readonly WorkspaceFileSearchMatch[]
  readonly truncated: boolean
  readonly incomplete: boolean
}

/** Searches names or relative paths inside one authorized directory (the
 * dsh 0.4 sixth `workspaceFiles` RPC). */
export async function workspaceFileSearch(
  rpc: RpcCaller,
  sessionId: string,
  location: WorkspaceLocation,
  request: WorkspaceFileSearchRequest,
  signal?: AbortSignal,
): Promise<WorkspaceFileSearchResult> {
  const value = await call(rpc, 'workspaceFiles/search', {
    workspaceFileScopeId: sessionId,
    location,
    request,
  }, signal) as WorkspaceFileSearchResult
  return value
}

/** The follow consumption result: the baseline plus every increment until
 * the carrier cancelled the stream. */
export interface WorkspaceFollowRun {
  readonly baseline: WorkspaceBaseline
  readonly increments: readonly WorkspaceFollowIncrement[]
}

/** The mux open face the follow run rides (the transport client's
 * `RemoteStreamMuxClient.open`; injected so tests script frames). */
export interface WorkspaceStreams {
  followWorkspace(signal: AbortSignal): AsyncIterable<WorkspaceFollowFrame>
}

/** Consumes one `workspace/follow` generation through the mux stream face
 * (the baseline first, then the adapter-tail increments until cancelled or
 * errored — no reconnect: the caller re-runs the loop on connection flip,
 * the same judgment the session timeline rides). */
export async function runWorkspaceFollow(
  streams: WorkspaceStreams,
  signal: AbortSignal,
  onBaseline: (baseline: WorkspaceBaseline) => void,
  onIncrement: (increment: WorkspaceFollowIncrement) => void,
): Promise<void> {
  for await (const frame of streams.followWorkspace(signal)) {
    if (frame.type === 'baseline') onBaseline(frame.value)
    else onIncrement(frame)
  }
}

/** The wire frame union (the `session.streams` decode already yields the
 * typed frames; this alias names the workspace shape). */
export type WorkspaceFollowFrame =
  | { readonly type: 'baseline'; readonly value: WorkspaceBaseline }
  | WorkspaceFollowIncrement

/** Archives one session (the dsh `workspace.archiveSession`). `stopActivity`
 * asks the providers to stop the session's running work instead of refusing
 * with `workspace/session-active`. */
export async function workspaceArchiveSession(
  rpc: RpcCaller,
  sessionId: string,
  stopActivity?: boolean,
): Promise<{ archivedSessionIds: readonly string[] }> {
  return await call(rpc, 'workspace/archiveSession', {
    sessionId,
    ...(stopActivity === undefined ? {} : { stopActivity }),
  }) as {
    archivedSessionIds: readonly string[]
  }
}

/** Archives every unarchived session of one workspace (the dsh 0.4
 * `workspace.archiveAllSessions`). */
export async function workspaceArchiveAllSessions(
  rpc: RpcCaller,
  workspaceId: string,
): Promise<{
  archivedSessionIds: readonly string[]
  newlyArchivedSessionIds: readonly string[]
}> {
  return await call(rpc, 'workspace/archiveAllSessions', { workspaceId }) as {
    archivedSessionIds: readonly string[]
    newlyArchivedSessionIds: readonly string[]
  }
}

/** Restores one archived session (the dsh `workspace.unarchiveSession`). */
export async function workspaceUnarchiveSession(
  rpc: RpcCaller,
  sessionId: string,
): Promise<{ archivedSessionIds: readonly string[] }> {
  return await call(rpc, 'workspace/unarchiveSession', { sessionId }) as {
    archivedSessionIds: readonly string[]
  }
}

/** Pins one session (the dsh `workspace.pinSession`). */
export async function workspacePinSession(
  rpc: RpcCaller,
  sessionId: string,
): Promise<{ pinnedSessionIds: readonly string[] }> {
  return await call(rpc, 'workspace/pinSession', { sessionId }) as {
    pinnedSessionIds: readonly string[]
  }
}

/** Drops one session's pin (the dsh `workspace.unpinSession`). */
export async function workspaceUnpinSession(
  rpc: RpcCaller,
  sessionId: string,
): Promise<{ pinnedSessionIds: readonly string[] }> {
  return await call(rpc, 'workspace/unpinSession', { sessionId }) as {
    pinnedSessionIds: readonly string[]
  }
}
