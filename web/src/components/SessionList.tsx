/** The session list (W1-e-3; the dsh `dom/27-process-expanded.body.html`
 * session tree rows transcribed).
 *
 * Rows render the backend's `session.list` rows in backend order — no client
 * re-ordering, no fabricated title: the display-title chain is the dsh
 * projection (title, cwd basename, id). The SHOW_MORE watermark starts at the
 * sample's base of 5 and expands to the full row count on click. The search
 * input lives in the sidebar's workspace search capsule (D30) and arrives
 * through `searchQuery`; backend search errors render as status lines
 * verbatim. The session rows inside the workspace tree come from
 * `WorkspaceGroups` (the dsh `role=tree` face); the flat group below is the
 * failed-baseline fallback (capability absence never breaks the face).
 */

import { useState, type JSX, type ReactNode } from 'react'
import type { SessionSummaryRow } from '../api/rpc.ts'
import type { SessionReadState } from '../api/session-status.ts'
import {
  WATERMARK_BASE,
  sessionRowTitleOf,
  workspaceTitleOf,
  completionOf,
  dotClass,
  relativeTime,
  rowStateOf,
  type SessionCompletion,
} from './presentation.ts'

/** The list's presentation inputs. */
export interface SessionListProps {
  readonly rows: readonly SessionSummaryRow[]
  readonly selectedId: string | undefined
  readonly error: string | undefined
  readonly onSelect: (sessionId: string) => void
  /** The workspace search capsule's query (D30; the sidebar owns the
   * input). Empty clears the filter. */
  readonly searchQuery?: string
  /** The wall clock (tests pin it; production defaults to `Date.now`). */
  readonly now?: () => number
  /** The workspace groups face (W4-a): when present, its groupSection
   * fragments render ahead of the flat group (the dsh sidebar shape:
   * grouped rows first). Absent keeps the flat behavior. */
  readonly workspaceGroups?: JSX.Element
  /** The session ids the tree face accounts (D18/P1: the flat group renders
   * only the rows the tree does NOT show — the dsh Ungrouped arm — so a
   * session created after the one-shot baseline read still gets a row and an
   * archived/accounted row never renders twice). */
  readonly accountedSessionIds?: ReadonlySet<string>
  /** The flat rows' header text: the dsh `group.ungrouped` label (未分组)
   * whenever the rows render outside the explicit flat mode — the stray
   * bucket (WEB-02: the fabricated workspace name is gone). Undefined
   * renders the rows bare (the dsh FlatList face, the 单列表 arm). */
  readonly flatHeading?: string
  /** The registry-global archive set (WEB-15): the flat arm honours the
   * same archived filter the tree arm does (the dsh `sessionVisible`
   * default hides them, `show` mixes them in, `only` restricts). */
  readonly archivedSessionIds?: readonly string[]
  /** The session-ordering mode (WEB-15; `updated` sorts newest-first with
   * the id as the tiebreak — the dsh `orderByRecency`; `manual` keeps the
   * backend order). */
  readonly orderBy?: 'manual' | 'updated'
  /** The archived-row filter (WEB-15; the dsh `ArchivedFilter`). */
  readonly archivedFilter?: 'default' | 'show' | 'only'
  /** The row menu face (W6-c): the anchor plus dropdown for one row. Absent
   * keeps the plain row (no dead action button). */
  readonly rowMenu?: (row: SessionSummaryRow) => ReactNode
  /** The host reading records (`sessionStatus/follow`, optional in tests). */
  readonly reading?: Readonly<Record<string, SessionReadState>>
}

/** The workspace session browser (`.wbRoot` inner list face). */
export function SessionList(props: SessionListProps): JSX.Element {
  const [watermark, setWatermark] = useState(WATERMARK_BASE)
  const now = props.now ?? (() => Date.now())
  const trimmed = (props.searchQuery ?? '').trim().toLowerCase()
  const archivedFilter = props.archivedFilter ?? 'default'
  const archived = new Set(props.archivedSessionIds ?? [])
  // The archived-row visibility choice (the dsh `ArchivedFilter`): `only`
  // restricts to archived rows, `show` includes them, `default` hides them.
  const archivedVisible = (sessionId: string): boolean =>
    archivedFilter === 'only'
      ? archived.has(sessionId)
      : archivedFilter === 'show' || !archived.has(sessionId)
  const unaccounted = props.accountedSessionIds === undefined
    ? props.rows
    : props.rows.filter((row) => !props.accountedSessionIds?.has(row.sessionId))
  const filtered = unaccounted.filter((row) => archivedVisible(row.sessionId))
  // The search merges the row title (含未命名) and the workspace basename
  // axes (dsh tree.ts:529 "title/Workspace substring matches"), so a
  // workspace-name query still finds its untitled rows (WEB-14 population).
  const searched = trimmed === ''
    ? filtered
    : filtered.filter((row) =>
      sessionRowTitleOf(row).toLowerCase().includes(trimmed)
      || (row.cwd !== undefined && workspaceTitleOf(row.cwd).toLowerCase().includes(trimmed)))
  const visibleRows = (props.orderBy ?? 'manual') === 'updated'
    ? [...searched].sort((left, right) =>
      right.updatedAt - left.updatedAt
      || (left.sessionId < right.sessionId ? -1 : 1))
    : searched
  const shown = visibleRows.slice(0, Math.max(watermark, 0))
  const hidden = visibleRows.length - shown.length
  // The flat arm answers a filter/search that empties a nonempty input
  // honestly (WEB-15) — the tree arm carries its own lines, and the copy
  // names the actual cause: a search miss, an archive-less archived-only
  // view, or rows hidden by the default archived filter.
  const emptyCause = props.error === undefined
    && props.workspaceGroups === undefined
    && props.rows.length > 0
    && visibleRows.length === 0
    ? (trimmed !== ''
      ? 'search'
      : archivedFilter === 'only'
        ? 'none-archived'
        : 'hidden-archived')
    : undefined
  return (
    <div
      className="list"
      id="sessionList"
      // D18: the workspace tree face is a real `tree` (the dsh
      // `_5XhDoq_list role="tree"`); the flat fallback (failed/empty
      // baseline) is a plain list, so the role rides the tree's presence.
      role={props.workspaceGroups !== undefined ? 'tree' : undefined}
      aria-label={props.workspaceGroups !== undefined ? 'Sessions' : undefined}
    >
      {props.workspaceGroups}
      {props.error !== undefined
        ? <div className="searchStatus">{props.error}</div>
        : null}
      {props.rows.length === 0 && props.error === undefined && props.workspaceGroups === undefined
        ? (
            <div className="emptySessions" role="status">
              <svg className="emptySessionsGlyph" width="24" height="24" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.2" aria-hidden="true">
                <path d="M14 9.2c0 2.7-2.69 4.8-6 4.8-.68 0-1.34-.09-1.96-.26L2 15l.74-2.3C1.66 11.6 1 10.5 1 9.2 1 6.5 3.69 4.4 7 4.4s7 2.1 7 4.8Z" strokeLinejoin="round" />
              </svg>
              <span>尚无会话</span>
            </div>
          )
        : null}
      {emptyCause === 'search' ? <div className="searchStatus">无匹配会话</div> : null}
      {emptyCause === 'none-archived' ? <div className="searchStatus">无已归档会话</div> : null}
      {emptyCause === 'hidden-archived' ? <div className="searchStatus">已归档会话已隐藏</div> : null}
      {visibleRows.length === 0
        ? null
        : (
            <div className="groupSection">
              {props.flatHeading !== undefined
                ? (
                    <button
                      type="button"
                      className="projectRow"
                      role={props.workspaceGroups !== undefined ? 'treeitem' : undefined}
                      aria-level={props.workspaceGroups !== undefined ? 1 : undefined}
                    >
                      <span className="slot">
                        <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><path d="M2.5 4.5A1.5 1.5 0 0 1 4 3h2.6l1.2 1.5H12A1.5 1.5 0 0 1 13.5 6v5A1.5 1.5 0 0 1 12 12.5H4A1.5 1.5 0 0 1 2.5 11v-6.5Z" strokeLinejoin="round" /></svg>
                      </span>
                      <span className="rowTitle">{props.flatHeading}</span>
                    </button>
                  )
                : null}
              {shown.map((row) => {
                const completion = archived.has(row.sessionId)
                  ? { unread: false, failed: false }
                  : completionOf(props.reading?.[row.sessionId], row.sessionId, props.selectedId)
                const state = rowStateOf(row, completion)
                return (
                  <SessionRow
                    key={row.sessionId}
                    row={row}
                    state={state}
                    completion={completion}
                    selected={row.sessionId === props.selectedId}
                    time={relativeTime(row.updatedAt, now())}
                    onSelect={props.onSelect}
                    rowMenu={props.rowMenu}
                  />
                )
              })}
              {hidden > 0
                ? (
                    <button
                      type="button"
                      className="sessionOverflowButton"
                      onClick={() => { setWatermark(visibleRows.length) }}
                    >
                      展开其余 {String(hidden)} 个会话
                    </button>
                  )
                : null}
            </div>
          )}
    </div>
  )
}

/** One session row: the selectable row and the action strip are siblings (a
 * menu trigger nested inside the row button would be an invalid control
 * nesting), so the strip's clicks never also open the session. */
function SessionRow(props: {
  readonly row: SessionSummaryRow
  readonly state: ReturnType<typeof rowStateOf>
  readonly completion: SessionCompletion
  readonly selected: boolean
  readonly time: string
  readonly onSelect: (sessionId: string) => void
  readonly rowMenu: ((row: SessionSummaryRow) => ReactNode) | undefined
}): JSX.Element {
  const title = sessionRowTitleOf(props.row)
  return (
    <div
      className={`sessionRowWrap${props.selected ? ' selected' : ''}`}
      data-id={props.row.sessionId}
    >
      <button
        type="button"
        className={props.selected ? 'sessionRow selected' : 'sessionRow'}
        data-id={props.row.sessionId}
        onClick={() => props.onSelect(props.row.sessionId)}
      >
        {props.state === 'idle'
          ? <span className="slot" />
          : (
              <span className="slot">
                <span
                  className={`dot ${dotClass(props.state)}`}
                  title={props.completion.failed ? '运行出错' : props.completion.unread ? '未读' : undefined}
                />
              </span>
            )}
        <span className="rowTitle">{title}</span>
        <span className="time">{props.time}</span>
      </button>
      {props.rowMenu !== undefined
        ? <span className="rowActions" onClick={(event) => { event.stopPropagation() }}>{props.rowMenu(props.row)}</span>
        : null}
    </div>
  )
}
