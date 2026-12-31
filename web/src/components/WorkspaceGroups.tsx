/** The workspace-grouped sidebar face and the file tree pane (W4-a; the dsh
 * `dom/10-workspace-chosen.html`/`27-process-expanded.body.html` sidebar
 * tree transcribed: `role=tree` > one `groupSection` per workspace with a
 * `projectRow` treeitem (folder + chevron + title) and its `sessionRow`
 * treeitem children (title + relative time).
 *
 * The grouping consumes `workspace.follow`'s baseline + increments; the
 * archived sessions leave the groups and pinned sessions float ahead (the
 * dsh pin semantics). A failed follow leaves the flat session list intact
 * (capability absence never breaks the existing face). The file tree
 * consumes `workspaceFiles.list` per expansion and `workspaceFiles.read`
 * per preview; errors render as status lines verbatim — no fabricated
 * tree, no fabricated content.
 */

import { useCallback, useEffect, useState, type JSX, type ReactNode } from 'react'
import {
  runWorkspaceFollow,
  workspaceBaseline,
  type WorkspaceBaseline,
  type WorkspaceDirectoryListing,
  type WorkspaceFileText,
  type WorkspaceFollowIncrement,
  type WorkspaceStreams,
} from '../api/workspace.ts'
import type { SessionReadState } from '../api/session-status.ts'
import { completionOf, dotClass, relativeTime, rowStateOf, sessionRowTitleOf, workspaceTitleOf } from './presentation.ts'
import { Menu } from './ui-primitives/index.ts'
import { WORKSPACE_CHANGED_EVENT } from '../api/workspace-events.ts'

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

/** Apply one `workspace/follow` increment to the current baseline. */
function applyWorkspaceIncrement(
  current: WorkspaceBaseline | undefined,
  increment: WorkspaceFollowIncrement,
): WorkspaceBaseline | undefined {
  if (increment.type === 'replace') return increment.value
  if (current === undefined) return current
  switch (increment.type) {
    case 'upsert': {
      const exists = current.items.some(item => item.workspaceId === increment.workspace.workspaceId)
      const items = exists
        ? current.items.map(item => item.workspaceId === increment.workspace.workspaceId ? increment.workspace : item)
        : [...current.items, increment.workspace]
      return { ...current, items }
    }
    case 'remove':
      return { ...current, items: current.items.filter(item => item.workspaceId !== increment.workspaceId) }
    case 'order': {
      const byId = new Map(current.items.map(item => [item.workspaceId, item]))
      const ordered = increment.workspaceIds.flatMap((id) => {
        const item = byId.get(id)
        return item === undefined ? [] : [item]
      })
      const seen = new Set(ordered.map(item => item.workspaceId))
      return { ...current, items: [...ordered, ...current.items.filter(item => !seen.has(item.workspaceId))] }
    }
    case 'archived':
      return { ...current, archivedSessionIds: increment.archivedSessionIds }
    case 'pinned':
      return { ...current, pinnedSessionIds: increment.pinnedSessionIds }
    case 'environment': {
      const exists = current.environments.some(
        environment => environment.environmentId === increment.environment.environmentId,
      )
      const environments = exists
        ? current.environments.map(environment =>
            environment.environmentId === increment.environment.environmentId ? increment.environment : environment)
        : [...current.environments, increment.environment]
      return { ...current, environments }
    }
    case 'environmentRemoved':
      return {
        ...current,
        environments: current.environments.filter(
          environment => environment.environmentId !== increment.environmentId,
        ),
      }
  }
}

/** Keeps the workspace baseline state (the groups render from it). The
 * `workspace/follow` stream carries the baseline plus every increment
 * (pin/archive/upsert/order), so row actions and other clients update the
 * sidebar without a reload; a missing stream falls back to one baseline read. */
export function useWorkspaceBaseline(
  rpc: WorkspaceCaller,
  streams?: WorkspaceStreams,
  connected = false,
): {
  baseline: WorkspaceBaseline | undefined
  error: string | undefined
  refresh: () => Promise<void>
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
    if (streams === undefined || !connected) {
      void refresh()
      return
    }
    const controller = new AbortController()
    void runWorkspaceFollow(
      streams,
      controller.signal,
      (value) => {
        setBaseline(value)
        setError(undefined)
      },
      (increment) => {
        setBaseline(current => applyWorkspaceIncrement(current, increment))
      },
    ).catch((reason: unknown) => {
      if (controller.signal.aborted) return
      setError(reason instanceof Error && 'code' in reason
        ? `${String(reason.code)}: ${reason.message}`
        : String(reason))
    })
    return () => { controller.abort() }
  }, [rpc, streams, connected, refresh])
  useEffect(() => {
    const onChanged = (): void => { void refresh() }
    window.addEventListener(WORKSPACE_CHANGED_EVENT, onChanged)
    return () => { window.removeEventListener(WORKSPACE_CHANGED_EVENT, onChanged) }
  }, [refresh])
  return { baseline, error, refresh }
}

/** One group's row inputs (the session rows the tree renders need the
 * summary fields the flat list carries). */
export interface WorkspaceGroupsRow {
  readonly sessionId: string
  readonly title?: string
  readonly cwd?: string
  readonly updatedAt: number
  /** The live running fact (the dsh row's leading dot). */
  readonly running?: boolean
  /** The list blank fact (the row-title rule's `新会话` arm; absent stays
   * false — the dsh cold cache-miss default). */
  readonly blank?: boolean
}

/** The tree rows' shared ArrowUp/ArrowDown walker (the `role=tree`
 * keyboard contract): focus moves to the adjacent visible tree row — the
 * project row or a session row — in document order. */
function treeArrowWalk(event: { key: string, currentTarget: EventTarget & Element, preventDefault: () => void }): void {
  if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return
  const rows = Array.from(
    document.querySelectorAll<HTMLElement>('#sessionList [role="treeitem"]'),
  )
  const index = rows.indexOf(event.currentTarget as HTMLElement)
  if (index === -1) return
  const next = event.key === 'ArrowDown' ? rows[index + 1] : rows[index - 1]
  if (next !== undefined) {
    next.focus()
    event.preventDefault()
  }
}

/** The workspace-grouped session tree (the dsh `role=tree` face: one
 * `groupSection` per workspace, its `projectRow` a `treeitem` with
 * folder + chevron + title, the accounted sessions as `sessionRow`
 * `treeitem`s with title + relative time). A workspace with no visible
 * sessions still renders its group header (WEB-03, the dsh
 * `groupByWorkspace` push-all rule) unless the archived-only view filters
 * it out — or a search is active, where the fr tree hides bare headers
 * (an fr deviation: the dsh search swaps to its SearchResults face; PRD
 * 19.2 条 155). With no workspaces at all the caller renders
 * the flat list. Clicking the project row toggles its children (the dsh
 * chevron semantics); clicking a session row selects it. */
export function WorkspaceGroups(props: {
  baseline: WorkspaceBaseline
  selectedId: string | undefined
  onSelect: (sessionId: string) => void
  /** The flat rows' id set (a session only renders in its group when the
   * backend session.list still carries it). */
  visibleSessionIds: ReadonlySet<string>
  /** The flat rows (D18: the display title/time chain reads the same
   * summary fields the flat list renders — a session's row is titled by
   * its durable title, else its cwd basename, never a bare id). */
  rows?: readonly WorkspaceGroupsRow[]
  /** The host reading records (`sessionStatus/follow`, optional in tests). */
  readonly reading?: Readonly<Record<string, SessionReadState>>
  /** The workspace search capsule's query (D30): filters the tree rows by
   * displayed title; a query matching nothing renders the honest empty line. */
  searchQuery?: string
  /** The per-row action menu (W6-c): rendered on every tree row so pin /
   * archive / fork / rename / copy stay reachable while the tree face is
   * active. Absent keeps the plain row. */
  rowMenu?: (row: WorkspaceGroupsRow) => ReactNode
  /** The wall clock (tests pin it; production defaults to `Date.now`). */
  now?: () => number
  /** The session-ordering mode (A5 view options; `updated` sorts each group's
   * rows newest-first, `manual` keeps the baseline order). */
  orderBy?: 'manual' | 'updated'
  /** The archived-row filter (A5 view options; `default` hides archived,
   * `show` includes them, `only` shows only archived). */
  archivedFilter?: 'default' | 'show' | 'only'
  /** The workspace row menu's rename/delete actions (dsh WorkspaceBrowser). */
  onRenameWorkspace?: (workspaceId: string, title: string) => void
  onDeleteWorkspace?: (workspaceId: string, title: string) => void
}): JSX.Element {
  const clock = props.now ?? (() => Date.now())
  const orderBy = props.orderBy ?? 'manual'
  const archivedFilter = props.archivedFilter ?? 'default'
  const byId = new Map((props.rows ?? []).map((row) => [row.sessionId, row]))
  const pinned = new Set(props.baseline.pinnedSessionIds)
  const archived = new Set(props.baseline.archivedSessionIds)
  const archivedVisible = (sessionId: string): boolean =>
    archivedFilter === 'only' ? archived.has(sessionId) : archivedFilter === 'show' || !archived.has(sessionId)
  const orderRows = (ids: readonly string[]): string[] =>
    orderBy === 'manual'
      ? [...ids]
      : [...ids].sort((left, right) => (byId.get(right)?.updatedAt ?? 0) - (byId.get(left)?.updatedAt ?? 0))
  const trimmed = (props.searchQuery ?? '').trim().toLowerCase()
  const matches = (sessionId: string): boolean => {
    if (trimmed === '') return true
    const row = byId.get(sessionId)
    if (row === undefined) return sessionId.toLowerCase().includes(trimmed)
    // Title (含未命名) + workspace basename axes (dsh tree.ts:529 merge).
    return sessionRowTitleOf(row).toLowerCase().includes(trimmed)
      || (row.cwd !== undefined && workspaceTitleOf(row.cwd).toLowerCase().includes(trimmed))
  }
  const groups: WorkspaceGroup[] = props.baseline.items.map((item) => ({
    workspaceId: item.workspaceId,
    title: item.title,
    sessionIds: orderRows(item.sessionIds.filter(
      (sessionId) => props.visibleSessionIds.has(sessionId)
        && archivedVisible(sessionId)
        && matches(sessionId),
    )),
  }))
  const anyRow = groups.some((group) => group.sessionIds.length > 0)
  // The flat arm's strays (the rows no baseline workspace accounts),
  // through the same archived/search filters the sibling SessionList
  // Ungrouped arm applies — the empty-state lines must agree with what
  // renders directly below them.
  const strays = (props.rows ?? []).filter((row) => {
    const accounted = props.baseline.items.some((item) => item.sessionIds.includes(row.sessionId))
    return !accounted
      && props.visibleSessionIds.has(row.sessionId)
      && archivedVisible(row.sessionId)
      && matches(row.sessionId)
  })
  return (
    <>
      {trimmed !== '' && !anyRow && strays.length === 0
        ? <div className="searchStatus">无匹配会话</div>
        : null}
      {archivedFilter === 'only' && trimmed === '' && !anyRow && strays.length === 0
        ? <div className="searchStatus">无已归档会话</div>
        : null}
      {groups.map((group) => {
        const accounted = group.sessionIds
        // WEB-03: an empty workspace group keeps its header (the dsh
        // `groupByWorkspace` pushes every caller-ordered group; the only
        // dsh skip is the archived-only view of an archive-less group,
        // tree.ts:358-360). The extra search-active skip is an fr
        // deviation (the dsh search swaps to its SearchResults face; the
        // fr search renders this tree, where bare headers under an
        // active query are noise) — registered in PRD 19.2 条 155.
        if (accounted.length === 0 && (trimmed !== '' || archivedFilter === 'only')) return null
        // Pinned sessions float ahead of unpinned ones (the dsh pin
        // semantics), each set keeping its manual order.
        const ordered = [
          ...accounted.filter((sessionId) => pinned.has(sessionId)),
          ...accounted.filter((sessionId) => !pinned.has(sessionId)),
        ]
        return (
          <WorkspaceGroupNode
            key={group.workspaceId}
            group={group}
            ordered={ordered}
            rows={byId}
            reading={props.reading}
            archivedSessionIds={archived}
            selectedId={props.selectedId}
            onSelect={props.onSelect}
            rowMenu={props.rowMenu}
            onRenameWorkspace={props.onRenameWorkspace}
            onDeleteWorkspace={props.onDeleteWorkspace}
            searchActive={trimmed !== ''}
            now={clock}
          />
        )
      })}
    </>
  )
}

/** The workspace row's ellipsis menu (rename/delete; the dsh
 * WorkspaceBrowser row actions). */
function WorkspaceRowMenu(props: {
  readonly title: string
  readonly onRename?: () => void
  readonly onDelete?: () => void
}): JSX.Element {
  const [open, setOpen] = useState(false)
  const items = [
    ...(props.onRename === undefined ? [] : [{ id: 'rename', label: '重命名' }]),
    ...(props.onDelete === undefined ? [] : [{ id: 'delete', label: '删除', danger: true }]),
  ]
  return (
    <Menu
      open={open}
      onClose={() => { setOpen(false) }}
      portal
      align="end"
      items={items}
      onSelect={(id) => {
        setOpen(false)
        if (id === 'rename') props.onRename?.()
        else if (id === 'delete') props.onDelete?.()
      }}
      anchor={(
        <button
          type="button"
          className="saRowButton workspaceRowMenuTrigger"
          aria-label={`工作区“${props.title}”的操作`}
          aria-haspopup="menu"
          aria-expanded={open}
          onClick={() => { setOpen((value) => !value) }}
        >
          <span aria-hidden="true">⋯</span>
        </button>
      )}
    />
  )
}

/** One workspace's subtree: the project row (a `treeitem` whose
 * `aria-expanded` toggles the session children) and its session rows. */
function WorkspaceGroupNode(props: {
  readonly group: WorkspaceGroup
  readonly ordered: readonly string[]
  readonly rows: ReadonlyMap<string, WorkspaceGroupsRow | undefined>
  readonly reading?: Readonly<Record<string, SessionReadState>>
  readonly archivedSessionIds: ReadonlySet<string>
  readonly selectedId: string | undefined
  readonly onSelect: (sessionId: string) => void
  readonly rowMenu?: (row: WorkspaceGroupsRow) => ReactNode
  readonly onRenameWorkspace?: (workspaceId: string, title: string) => void
  readonly onDeleteWorkspace?: (workspaceId: string, title: string) => void
  /** A search is active: the node stays open so matches are never hidden
   * inside a collapsed group (the silent no-feedback defect). */
  readonly searchActive?: boolean
  readonly now: () => number
}): JSX.Element {
  // The dsh default is expanded (both reference DOMs show
  // `aria-expanded="true"` with the children rendered).
  const [expandedState, setExpanded] = useState(true)
  const expanded = props.searchActive === true || expandedState
  return (
    <div className="groupSection" style={{ ['--dsh-workspace-indent' as string]: '0px' }}>
      <div
        className="projectRow"
        role="treeitem"
        aria-expanded={expanded}
        title={props.group.title}
      >
        <button
          type="button"
          className="projectRowMain"
          aria-expanded={expanded}
          tabIndex={0}
          onClick={() => { setExpanded((value) => !value) }}
          onKeyDown={(event) => {
            // The dsh tree item keys: Right expands, Left collapses, Up/Down
            // walk the rows.
            if (event.key === 'ArrowRight') { setExpanded(true); event.preventDefault() }
            else if (event.key === 'ArrowLeft') { setExpanded(false); event.preventDefault() }
            else treeArrowWalk(event)
          }}
        >
          <span className="slot slotFolder" aria-hidden="true">
            <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1" aria-hidden="true"><path d="M1.5 3.1c0-.55.45-1 1-1h2.93c.24 0 .48.09.66.25l1.62 1.43c.18.16.42.25.66.25h5.12c.55 0 1 .45 1 1v7.85c0 .55-.45 1-1 1H2.5c-.55 0-1-.45-1-1V4.04V3.1Z" /><path d="M3.64 7.67h8.73" /></svg>
          </span>
          <span className="slot slotChevron" aria-hidden="true">
            <svg className={expanded ? 'arrow expanded' : 'arrow'} width="14" height="14" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true"><path d="M5.5 4.5c0-.09.03-.18.07-.26.05-.08.11-.14.2-.19.08-.04.18-.06.27-.05.09.01.18.04.25.1l4.67 3.5c.06.05.11.11.15.18.03.07.05.15.05.22 0 .08-.02.15-.05.22-.04.07-.09.13-.15.18l-4.67 3.5c-.07.06-.16.09-.25.1-.09.01-.19-.01-.27-.05-.09-.05-.15-.11-.2-.19a.44.44 0 0 1-.07-.26v-7Z" /></svg>
          </span>
          <span className="projectText"><span className="rowTitle">{props.group.title}</span></span>
        </button>
        {(props.onRenameWorkspace !== undefined || props.onDeleteWorkspace !== undefined)
          ? (
              <WorkspaceRowMenu
                title={props.group.title}
                onRename={props.onRenameWorkspace === undefined
                  ? undefined
                  : () => { props.onRenameWorkspace?.(props.group.workspaceId, props.group.title) }}
                onDelete={props.onDeleteWorkspace === undefined
                  ? undefined
                  : () => { props.onDeleteWorkspace?.(props.group.workspaceId, props.group.title) }}
              />
            )
          : null}
      </div>
      {expanded
        ? props.ordered.map((sessionId) => {
            const row = props.rows.get(sessionId)
            const title = row === undefined
              ? sessionId
              : sessionRowTitleOf(row)
            const time = row === undefined ? undefined : relativeTime(row.updatedAt, props.now())
            const completion = props.archivedSessionIds.has(sessionId)
              ? { unread: false, failed: false }
              : completionOf(props.reading?.[sessionId], sessionId, props.selectedId)
            const state = row === undefined
              ? 'idle'
              : rowStateOf({ running: row.running === true }, completion)
            return (
              <div
                className={`sessionRowWrap${sessionId === props.selectedId ? ' selected' : ''}`}
                key={sessionId}
                data-id={sessionId}
              >
                <button
                  type="button"
                  className={sessionId === props.selectedId ? 'sessionRow selected' : 'sessionRow'}
                  role="treeitem"
                  aria-selected={sessionId === props.selectedId}
                  data-id={sessionId}
                  tabIndex={0}
                  onClick={() => props.onSelect(sessionId)}
                  onKeyDown={treeArrowWalk}
                >
                  {state === 'idle'
                    ? <span className="slot" />
                    : (
                        <span className="slot">
                          <span
                            className={`dot ${dotClass(state)}`}
                            title={completion.failed ? '运行出错' : completion.unread ? '未读' : undefined}
                          />
                        </span>
                      )}
                  <span className="rowTitle">{title}</span>
                  {time !== undefined ? <span className="time">{time}</span> : null}
                </button>
                {props.rowMenu !== undefined && row !== undefined
                  ? (
                      <span className="rowActions" onClick={(event) => { event.stopPropagation() }}>
                        {props.rowMenu(row)}
                      </span>
                    )
                  : null}
              </div>
            )
          })
        : null}
    </div>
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
