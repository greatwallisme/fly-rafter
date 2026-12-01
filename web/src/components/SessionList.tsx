/** The session list (W1-e-3; sample sidebar DOM verbatim).
 *
 * Rows render the backend's `session.list` rows in backend order — no client
 * re-ordering, no fabricated title: the display-title chain is the dsh
 * projection (title, cwd basename, id). The SHOW_MORE watermark starts at the
 * sample's base of 5 and expands to the full row count on click. Search
 * filters rows client-side over the displayed title; backend search errors
 * render as status lines verbatim.
 */

import { useState, type JSX, type ReactNode } from 'react'
import type { SessionSummaryRow } from '../api/rpc.ts'
import {
  WATERMARK_BASE,
  displayTitleOf,
  dotClass,
  relativeTime,
  rowStateOf,
} from './presentation.ts'

/** The list's presentation inputs. */
export interface SessionListProps {
  readonly rows: readonly SessionSummaryRow[]
  readonly selectedId: string | undefined
  readonly error: string | undefined
  readonly onSelect: (sessionId: string) => void
  readonly onSearch: ((query: string) => void) | undefined
  /** The wall clock (tests pin it; production defaults to `Date.now`). */
  readonly now?: () => number
  /** The workspace groups face (W4-a): when present, its groupSection
   * fragments render ahead of the flat group (the dsh sidebar shape:
   * grouped rows first). Absent keeps the W1-e-3 flat behavior. */
  readonly workspaceGroups?: JSX.Element
  /** The row menu face (W6-c): the anchor plus dropdown for one row. Absent
   * keeps the plain row (no dead action button). */
  readonly rowMenu?: (row: SessionSummaryRow) => ReactNode
}

/** The workspace session browser (`.wbRoot` inner list face). */
export function SessionList(props: SessionListProps): JSX.Element {
  const [query, setQuery] = useState('')
  const [watermark, setWatermark] = useState(WATERMARK_BASE)
  const now = props.now ?? (() => Date.now())
  const trimmed = query.trim().toLowerCase()
  const visibleRows = trimmed === ''
    ? props.rows
    : props.rows.filter((row) =>
      displayTitleOf(row.title, row.cwd, row.sessionId).toLowerCase().includes(trimmed))
  const shown = visibleRows.slice(0, Math.max(watermark, 0))
  const hidden = visibleRows.length - shown.length
  return (
    <div className="list" id="sessionList">
      {props.workspaceGroups}
      {props.rows.length === 0 && props.error === undefined
        ? (
            <div className="emptySessions" role="status">
              <svg className="emptySessionsGlyph" width="24" height="24" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.2" aria-hidden="true">
                <path d="M14 9.2c0 2.7-2.69 4.8-6 4.8-.68 0-1.34-.09-1.96-.26L2 15l.74-2.3C1.66 11.6 1 10.5 1 9.2 1 6.5 3.69 4.4 7 4.4s7 2.1 7 4.8Z" strokeLinejoin="round" />
              </svg>
              <span>尚无会话</span>
            </div>
          )
        : null}
      {props.rows.length === 0 && props.error === undefined
        ? null
        : (
            <div className="groupSection">
              <button type="button" className="projectRow">
                <span className="slot">
                  <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><path d="M2.5 4.5A1.5 1.5 0 0 1 4 3h2.6l1.2 1.5H12A1.5 1.5 0 0 1 13.5 6v5A1.5 1.5 0 0 1 12 12.5H4A1.5 1.5 0 0 1 2.5 11v-6.5Z" strokeLinejoin="round" /></svg>
                </span>
                <span className="rowTitle">fly-rafter</span>
              </button>
              {props.error !== undefined
                ? <div className="searchStatus">{props.error}</div>
                : null}
              {shown.map((row) => {
                const state = rowStateOf(row)
                return (
                  <SessionRow
                    key={row.sessionId}
                    row={row}
                    state={state}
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
              {trimmed !== '' && visibleRows.length === 0
                ? <div className="searchStatus">无匹配会话</div>
                : null}
            </div>
          )}
      <input
        className="searchInput"
        id="sessionSearch"
        type="text"
        placeholder="搜索会话名称"
        value={query}
        onChange={(event) => {
          setQuery(event.target.value)
          props.onSearch?.(event.target.value)
        }}
      />
    </div>
  )
}

/** One session row: the selectable row and the action strip are siblings (a
 * menu trigger nested inside the row button would be an invalid control
 * nesting), so the strip's clicks never also open the session. */
function SessionRow(props: {
  readonly row: SessionSummaryRow
  readonly state: ReturnType<typeof rowStateOf>
  readonly selected: boolean
  readonly time: string
  readonly onSelect: (sessionId: string) => void
  readonly rowMenu: ((row: SessionSummaryRow) => ReactNode) | undefined
}): JSX.Element {
  const title = displayTitleOf(props.row.title, props.row.cwd, props.row.sessionId)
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
                <span className={`dot ${dotClass(props.state)}`} />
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
