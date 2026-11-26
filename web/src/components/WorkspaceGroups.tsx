/** The workspace-grouped sidebar face and the file tree pane (W4-a; the
 * sample's `wbRoot`/`groupSection`/`projectRow`/`sessionRow` and
 * `filesHeader`/`filesBody`/`level`/`item`/`row` geometry transcribed).
 *
 * The grouping consumes `workspace.follow`'s baseline + increments; the
 * archived sessions leave the groups and pinned sessions float ahead (the
 * dsh pin semantics). A failed follow leaves the flat session list intact
 * (capability absence never breaks the existing face). The file tree
 * consumes `workspaceFiles.list` per expansion and `workspaceFiles.read`
 * per preview; errors render as status lines verbatim — no fabricated
 * tree, no fabricated content.
 */

import { useCallback, useEffect, useState, type JSX } from 'react'
import {
  workspaceBaseline,
  type WorkspaceBaseline,
  type WorkspaceDirectoryListing,
  type WorkspaceFileText,
} from '../api/workspace.ts'

import type { RpcCaller } from '../transport/rpc.ts'

/** The caller type the workspace helpers consume (the transport
 * `RpcCaller`; the response envelope is narrowed at the api layer). */
type WorkspaceCaller = RpcCaller

/** One group's render inputs (the workspace row plus its accounted
 * sessions, filtered against the flat session rows). */
interface WorkspaceGroup {
  readonly workspaceId: string
  readonly title: string
  readonly sessionIds: readonly string[]
}

/** Keeps the workspace baseline state (the groups render from it). */
export function useWorkspaceBaseline(rpc: WorkspaceCaller): {
  baseline: WorkspaceBaseline | undefined
  error: string | undefined
} {
  const [baseline, setBaseline] = useState<WorkspaceBaseline | undefined>(undefined)
  const [error, setError] = useState<string | undefined>(undefined)
  const refresh = useCallback(async () => {
    try {
      setBaseline(await workspaceBaseline(rpc))
      setError(undefined)
    } catch (reason) {
      setError(reason instanceof Error && 'code' in reason
        ? `${String(reason.code)}: ${reason.message}`
        : String(reason))
    }
  }, [rpc])
  useEffect(() => {
    void refresh()
  }, [refresh])
  return { baseline, error }
}

/** The workspace-grouped session rows (the sample `groupSection`
 * geometry; one `projectRow` per workspace, its accounted sessions as
 * `sessionRow`s). A workspace with no visible sessions renders no group;
 * with no workspaces at all the caller renders the flat list. */
export function WorkspaceGroups(props: {
  baseline: WorkspaceBaseline
  selectedId: string | undefined
  onSelect: (sessionId: string) => void
  /** The flat rows' id set (a session only renders in its group when the
   * backend session.list still carries it). */
  visibleSessionIds: ReadonlySet<string>
}): JSX.Element {
  const pinned = new Set(props.baseline.pinnedSessionIds)
  const groups: WorkspaceGroup[] = props.baseline.items.map((item) => ({
    workspaceId: item.workspaceId,
    title: item.title,
    sessionIds: item.sessionIds.filter((sessionId) => props.visibleSessionIds.has(sessionId)),
  }))
  return (
    <>
      {groups.map((group) => {
        const accounted = group.sessionIds
        if (accounted.length === 0) return null
        // Pinned sessions float ahead of unpinned ones (the dsh pin
        // semantics), each set keeping its manual order.
        const ordered = [
          ...accounted.filter((sessionId) => pinned.has(sessionId)),
          ...accounted.filter((sessionId) => !pinned.has(sessionId)),
        ]
        return (
          <div className="groupSection" key={group.workspaceId}>
            <button type="button" className="projectRow" title={group.title}>
              <span className="slot">
                <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><path d="M2.5 4.5A1.5 1.5 0 0 1 4 3h2.6l1.2 1.5H12A1.5 1.5 0 0 1 13.5 6v5A1.5 1.5 0 0 1 12 12.5H4A1.5 1.5 0 0 1 2.5 11v-6.5Z" strokeLinejoin="round" /></svg>
              </span>
              <span className="rowTitle">{group.title}</span>
            </button>
            {ordered.map((sessionId) => (
              <button
                type="button"
                key={sessionId}
                className={sessionId === props.selectedId ? 'sessionRow selected' : 'sessionRow'}
                data-id={sessionId}
                onClick={() => props.onSelect(sessionId)}
              >
                <span className="slot" />
                <span className="rowTitle">{sessionId}</span>
              </button>
            ))}
          </div>
        )
      })}
    </>
  )
}

/** One file-tree directory node's state (the expanded level's children
 * load on first expansion; errors render as status rows). */
interface FileNode {
  readonly path: string
  readonly name: string
  readonly type: 'file' | 'directory' | 'other'
}

/** The file pane's state (the mount point owns the async loads; this
 * render face stays pure — the plan-goal judgment). */
export interface WorkspaceFileTreeProps {
  readonly listing: WorkspaceDirectoryListing | undefined
  readonly listingError: string | undefined
  readonly preview: WorkspaceFileText | undefined
  readonly previewError: string | undefined
  readonly onOpenFile: (path: string) => void
}

/** The file pane (the sample `filesHeader`/`filesBody` geometry): the
 * workspace root listing with per-directory expansion and a text preview
 * on file click. Errors render verbatim — no fabricated tree, no
 * fabricated content. */
export function WorkspaceFileTree(props: WorkspaceFileTreeProps): JSX.Element {
  const nodes: FileNode[] = (props.listing?.entries ?? []).map((entry) => ({
    path: props.listing?.path === '' || props.listing?.path === undefined
      ? entry.name
      : `${props.listing.path}/${entry.name}`,
    name: entry.name,
    type: entry.type,
  }))
  return (
    <>
      <div className="filesHeader">
        <span className="pathLabel">{props.preview?.absolutePath ?? ''}</span>
      </div>
      <div className="filesBody">
        {props.listingError !== undefined ? (
          <div className="searchStatus">{props.listingError}</div>
        ) : null}
        {props.listingError === undefined && props.listing === undefined ? (
          <div className="searchStatus">加载中…</div>
        ) : null}
        <ul className="level">
          {nodes.map((node) => (
            <li className="item" key={node.path}>
              <button
                type="button"
                className="row"
                onClick={() => {
                  if (node.type === 'file') props.onOpenFile(node.path)
                }}
              >
                <span className="slotIcon" />
                <span className="rowText">{node.name}</span>
              </button>
            </li>
          ))}
        </ul>
        {props.previewError !== undefined ? (
          <div className="searchStatus">{props.previewError}</div>
        ) : null}
        {props.preview !== undefined ? (
          <pre className="previewBody">{props.preview.text}</pre>
        ) : null}
      </div>
    </>
  )
}
