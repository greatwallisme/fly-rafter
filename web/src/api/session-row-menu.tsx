/** The session row's menu and notice wiring (W6-c).
 *
 * `useSessionRowMenu` builds the per-row `Menu` anchor and its five entries
 * over the row actions the app supplies; `useRowNotice` holds the one notice
 * on display and its presentation, mirroring the dsh keyed row toast.
 *
 * The menu is portal-rendered (a sidebar row's overflow would otherwise crop
 * it) and closes on pointer leave, exactly as dsh's row menu does.
 */

import { useCallback, useRef, useState, type JSX } from 'react'
import { Menu } from '../components/menu/Menu.tsx'
import { IconEllipsisOutlineRegular } from '../components/icons.tsx'
import {
  ArchiveSessionMenuItem,
  ArchiveSessionRowButton,
  ForkSessionMenuItem,
  PinSessionMenuItem,
  PinSessionRowButton,
  ReadStateSessionMenuItem,
  RenameSessionMenuItem,
  SessionIdMenuItem,
  presentNotice,
  type NoticeActions,
  type PresentedNotice,
  type RowActions,
  type RowNotice,
  type SessionRenameTarget,
  type SessionRowState,
} from '../components/session-actions/rows.tsx'
import type { SessionSummaryRow } from './rpc.ts'
import { sessionRowTitleOf } from '../components/presentation.ts'

/** The membership facts one row menu needs. */
export interface RowMembership {
  readonly pinned: boolean
  readonly archived: boolean
}

/** Everything a row menu needs from the application. */
export interface SessionRowMenuInput {
  readonly row: SessionSummaryRow
  readonly membership: RowMembership
  readonly actions: RowActions
  /** Whether this session may be forked (default true when the host exposes
   * no per-session access snapshot). */
  readonly forkAllowed: boolean
}

/** The render face the session list calls per row. */
export type SessionRowMenuRenderer = (row: SessionSummaryRow, membership: RowMembership) => JSX.Element

/** The fork-access fact one row menu reads. */
export interface RowAccess {
  readonly forkAllowed: boolean
  readonly completionUnread?: boolean
  readonly readingReady?: boolean
}

/**
 * Build the per-row menu renderer.
 * @param inputFor - combines the row with its membership and access facts.
 * @param actions - the row action callbacks.
 * @returns a renderer the session list calls per row.
 */
export function useSessionRowMenu(
  inputFor: (row: SessionSummaryRow, membership: RowMembership) => RowMembership & RowAccess,
  actions: RowActions,
): SessionRowMenuRenderer {
  return useCallback((row: SessionSummaryRow, membership: RowMembership) => {
    const facts = inputFor(row, membership)
    return (
      <SessionRowMenu
        row={row}
        state={{
          pinned: facts.pinned,
          archived: facts.archived,
          forkAllowed: facts.forkAllowed,
          completionUnread: facts.completionUnread,
          readingReady: facts.readingReady,
        }}
        actions={actions}
      />
    )
  }, [inputFor, actions])
}

/** One row's ellipsis trigger and dropdown. */
function SessionRowMenu(props: {
  readonly row: SessionSummaryRow
  readonly state: SessionRowState
  readonly actions: RowActions
}): JSX.Element {
  const [open, setOpen] = useState(false)
  const displayTitle = sessionRowTitleOf(props.row)
  const rowProps = {
    sessionId: props.row.sessionId,
    displayTitle,
    // The rename dialog opens on the raw durable title (dsh Rows.tsx:642
    // passes `row.title` verbatim): an untitled session prefills empty
    // instead of the display fallback (WEB-13).
    renameTitle: props.row.title ?? '',
    state: props.state,
    actions: props.actions,
    setMenuOpen: setOpen,
  }
  return (
    <span className="sessionRowMenu">
      <Menu
        open={open}
        onClose={() => { setOpen(false) }}
        portal
        closeOnPointerLeave
        align="end"
        anchor={(
          <button
            type="button"
            className="saRowButton sessionRowMenuTrigger"
            aria-label={`会话“${displayTitle}”的操作`}
            aria-haspopup="menu"
            aria-expanded={open}
            onClick={() => { setOpen((value) => !value) }}
          >
            <IconEllipsisOutlineRegular />
          </button>
        )}
      >
        <PinSessionMenuItem {...rowProps} />
        <RenameSessionMenuItem {...rowProps} />
        <ReadStateSessionMenuItem {...rowProps} />
        <ForkSessionMenuItem {...rowProps} />
        <ArchiveSessionMenuItem {...rowProps} />
        <SessionIdMenuItem {...rowProps} />
      </Menu>
      <PinSessionRowButton {...rowProps} />
      <ArchiveSessionRowButton {...rowProps} />
    </span>
  )
}

/** The row notice state: the one notice on display and the raiser. */
export interface RowNoticeHost {
  readonly notice: RowNotice | null
  readonly dismiss: () => void
  readonly raise: (notice: RowNotice) => void
}

/**
 * Hold the one row notice on display.
 * @param actions - the notice button callbacks.
 * @param onPresented - called with each presentation so the caller can raise a
 * toast (the notice renders through the app's toast surface).
 * @returns the notice state and its presentation.
 */
export function useRowNotice(
  actions: NoticeActions,
  onPresented: (presented: PresentedNotice) => void,
): RowNoticeHost {
  const [notice, setNotice] = useState<RowNotice | null>(null)
  const actionsRef = useRef(actions)
  actionsRef.current = actions
  // The presenter identity is not part of `raise`'s identity: an inline
  // arrow from the caller would otherwise rebuild `raise` (and any memo
  // depending on it) every render.
  const onPresentedRef = useRef(onPresented)
  onPresentedRef.current = onPresented
  const dismiss = useCallback(() => { setNotice(null) }, [])
  const raise = useCallback((next: RowNotice) => {
    setNotice(next)
    onPresentedRef.current(presentNotice(next, dismiss, actionsRef.current))
  }, [dismiss])
  return { notice, dismiss, raise }
}

/** The rename-request holder the dialog reads (one pending request at a time). */
export function useRenameRequest(): {
  readonly request: SessionRenameTarget | null
  readonly open: (sessionId: string, currentTitle: string) => void
  readonly settle: () => void
} {
  const [request, setRequest] = useState<SessionRenameTarget | null>(null)
  const open = useCallback((sessionId: string, currentTitle: string) => {
    setRequest({ sessionId, currentTitle })
  }, [])
  const settle = useCallback(() => { setRequest(null) }, [])
  return { request, open, settle }
}
