/** The session row's action surfaces (W6-c; transcribed from dsh
 * `ui-workspace/src/client/session-actions/` + `toast/register.ts`).
 *
 * Five menu entries (pin / rename / fork / archive / list-id) in that order,
 * the matching hover buttons, the rename dialog, and the keyed row notice.
 * The project has no CSS-module dependency: styles live in
 * `web/src/styles/session-actions.css`.
 *
 * Every business write arrives through an injected callback; these components
 * own presentation and the menu-dismiss-then-act ordering only.
 */

import { useRef, useState, type JSX } from 'react'
import {
  IconArchiveOutlineRegular,
  IconBranchOutlineRegular,
  IconCopyOutlineRegular,
  IconEditOutlineRegular,
  IconPinFillRegular,
  IconPinOutlineRegular,
  IconUnarchiveOutlineRegular,
} from '../icons.tsx'
import { MenuItemButton } from '../menu/Menu.tsx'

/** One session's membership facts the rows read. */
export interface SessionRowState {
  readonly pinned: boolean
  readonly archived: boolean
  /** Whether this session may be forked (the dsh `useSessionAccess(sessionId, 'session/fork')`). */
  readonly forkAllowed: boolean
  /** Whether the row currently reads unread (the sidebar dot status). */
  readonly completionUnread?: boolean
  /** Whether the host reading table has a live baseline. */
  readonly readingReady?: boolean
}

/** The callbacks the row entries invoke (all business writes). */
export interface RowActions {
  readonly pinSession: (sessionId: string) => void
  readonly unpinSession: (sessionId: string) => void
  readonly archiveSession: (sessionId: string) => void
  readonly unarchiveSession: (sessionId: string) => void
  readonly forkSession: (sessionId: string) => void
  readonly copySessionId: (sessionId: string) => void
  readonly requestSessionRename: (sessionId: string, currentTitle: string) => void
  /** Mark one row read or unread (absent hides the menu entry). */
  readonly markSessionRead?: (sessionId: string, unread: boolean) => void
}

/** The shared props every row entry takes. */
export interface RowActionProps {
  readonly sessionId: string
  readonly displayTitle: string
  /** The raw durable title for the rename prefill (dsh Rows.tsx:642 passes
   * `row.title` verbatim: an untitled session prefills empty). */
  readonly renameTitle: string
  readonly state: SessionRowState
  readonly actions: RowActions
  /** Close the row menu (the owner's state setter). */
  readonly setMenuOpen: (open: boolean) => void
  /** Localized labels (the dsh `t` seat; absent falls back to the zh default). */
  readonly locale?: RowLocale
}

/** The label lookup the entries use (the dsh `t`). */
export interface RowLocale {
  readonly pinSession: string
  readonly unpinSession: string
  readonly rename: string
  readonly fork: string
  readonly archiveSession: string
  readonly unarchiveSession: string
  readonly sessionId: string
  readonly actionsPin: string
  readonly actionsUnpin: string
  readonly actionsArchive: string
  readonly actionsUnarchive: string
}

/**
 * Menu row (order 100): pin or unpin by the row's current state; absent on
 * archived rows.
 */
export function PinSessionMenuItem(props: RowActionProps): JSX.Element | null {
  if (props.state.archived) return null
  const { pinned } = props.state
  return (
    <MenuItemButton
      icon={pinned ? <IconPinFillRegular /> : <IconPinOutlineRegular />}
      onSelect={() => {
        props.setMenuOpen(false)
        ;(pinned ? props.actions.unpinSession : props.actions.pinSession)(props.sessionId)
      }}
    >
      {pinned ? props.locale?.unpinSession ?? '取消置顶' : props.locale?.pinSession ?? '置顶会话'}
    </MenuItemButton>
  )
}

/**
 * Menu row (order 200): ask for the rename dialog, seeded with the row's
 * current title.
 */
export function RenameSessionMenuItem(props: RowActionProps): JSX.Element {
  return (
    <MenuItemButton
      icon={<IconEditOutlineRegular />}
      onSelect={() => {
        props.setMenuOpen(false)
        props.actions.requestSessionRename(props.sessionId, props.renameTitle)
      }}
    >
      {props.locale?.rename ?? '重命名'}
    </MenuItemButton>
  )
}

/** Menu row (order 250): mark the session read or unread; hidden on archived
 * rows and disabled until the reading baseline is ready. */
export function ReadStateSessionMenuItem(props: RowActionProps): JSX.Element | null {
  if (props.state.archived || props.actions.markSessionRead === undefined) return null
  const unread = props.state.completionUnread === true
  const label = unread ? '标为已读' : '标为未读'
  return (
    <MenuItemButton
      icon={(
        <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true">
          <rect x="2.2" y="3.5" width="11.6" height="9" rx="1.6" />
          <path d="m2.8 4.6 5.2 4 5.2-4" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      )}
      disabled={props.state.readingReady !== true}
      onSelect={() => {
        props.setMenuOpen(false)
        props.actions.markSessionRead?.(props.sessionId, !unread)
      }}
    >
      {label}
    </MenuItemButton>
  )
}

/** Menu row (order 300): fork at the session's last completed turn; absent
 * when the caller may not fork this session. */
export function ForkSessionMenuItem(props: RowActionProps): JSX.Element | null {
  if (!props.state.forkAllowed) return null
  return (
    <MenuItemButton
      icon={<IconBranchOutlineRegular />}
      onSelect={() => {
        props.setMenuOpen(false)
        props.actions.forkSession(props.sessionId)
      }}
    >
      {props.locale?.fork ?? '分叉会话'}
    </MenuItemButton>
  )
}

/** Menu row (order 400): archive, or restore an archived row. */
export function ArchiveSessionMenuItem(props: RowActionProps): JSX.Element {
  const { archived } = props.state
  return (
    <MenuItemButton
      icon={archived ? <IconUnarchiveOutlineRegular size={14} /> : <IconArchiveOutlineRegular size={14} />}
      onSelect={() => {
        props.setMenuOpen(false)
        ;(archived ? props.actions.unarchiveSession : props.actions.archiveSession)(props.sessionId)
      }}
    >
      {archived
        ? props.locale?.unarchiveSession ?? '取消归档'
        : props.locale?.archiveSession ?? '归档会话'}
    </MenuItemButton>
  )
}

/** Menu row (order 450): copy the complete id after dismissing the row menu. */
export function SessionIdMenuItem(props: RowActionProps): JSX.Element {
  return (
    <MenuItemButton
      icon={<IconCopyOutlineRegular />}
      onSelect={() => {
        props.setMenuOpen(false)
        props.actions.copySessionId(props.sessionId)
      }}
    >
      {props.locale?.sessionId ?? '复制 Session ID'}
    </MenuItemButton>
  )
}

/** Hover button (order 100): archive, or restore an archived row. */
export function ArchiveSessionRowButton(props: RowActionProps): JSX.Element {
  const { archived } = props.state
  const label = archived
    ? props.locale?.actionsUnarchive ?? '取消归档'
    : props.locale?.actionsArchive ?? '归档会话'
  return (
    <button
      type="button"
      className="saRowButton"
      aria-label={label}
      title={label}
      onClick={() => {
        ;(archived ? props.actions.unarchiveSession : props.actions.archiveSession)(props.sessionId)
      }}
    >
      {archived ? <IconUnarchiveOutlineRegular size={14} /> : <IconArchiveOutlineRegular size={14} />}
    </button>
  )
}

/** Hover button (order 200): pin, or unpin a pinned row; absent on archived
 * rows. */
export function PinSessionRowButton(props: RowActionProps): JSX.Element | null {
  if (props.state.archived) return null
  const { pinned } = props.state
  const label = pinned
    ? props.locale?.actionsUnpin ?? '取消置顶'
    : props.locale?.actionsPin ?? '置顶会话'
  return (
    <button
      type="button"
      className="saRowButton"
      aria-label={label}
      title={label}
      onClick={() => {
        ;(pinned ? props.actions.unpinSession : props.actions.pinSession)(props.sessionId)
      }}
    >
      {pinned ? <IconPinFillRegular size={14} /> : <IconPinOutlineRegular size={14} />}
    </button>
  )
}

/** One pending rename request (the dsh `SessionRenameTarget`). */
export interface SessionRenameTarget {
  readonly sessionId: string
  readonly currentTitle: string
}

/** The rename dialog's injected behavior. */
export interface RenameDialogProps {
  readonly request: SessionRenameTarget | null
  readonly settle: () => void
  readonly renameSession: (sessionId: string, title: string) => Promise<void>
}

/**
 * The rename dialog (the dsh `SessionRenameDialog`): keyed by the session so a
 * new request starts a fresh draft; in-flight and error state die with it.
 * Sessions have no client-side name-conflict rule and an unchanged title is
 * NOT blocked. An unnamed session starts with an empty draft and requires a
 * name.
 */
export function SessionRenameDialog(props: RenameDialogProps): JSX.Element | null {
  if (props.request === null) return null
  return (
    <RenameForm
      key={props.request.sessionId}
      request={props.request}
      renameSession={props.renameSession}
      onSettle={props.settle}
    />
  )
}

/** One request's dialog. */
function RenameForm({
  request, renameSession, onSettle,
}: {
  readonly request: SessionRenameTarget
  readonly renameSession: (sessionId: string, title: string) => Promise<void>
  readonly onSettle: () => void
}): JSX.Element {
  const [draft, setDraft] = useState(request.currentTitle)
  const [renaming, setRenaming] = useState(false)
  const [error, setError] = useState<string | null>(null)
  // IME composition: Enter that commits a composition must not submit.
  const composingRef = useRef(false)
  const trimmed = draft.trim()
  const blocked = renaming || trimmed === ''
  const close = (): void => {
    if (renaming) return
    onSettle()
  }
  const confirm = (): void => {
    if (blocked) return
    setRenaming(true)
    setError(null)
    renameSession(request.sessionId, trimmed).then(() => {
      setRenaming(false)
      onSettle()
    }).catch((reason: unknown) => {
      setRenaming(false)
      setError(reason instanceof Error ? reason.message : String(reason))
    })
  }
  return (
    <div
      className="saModalBackdrop"
      onClick={(event) => {
        if (event.target === event.currentTarget) close()
      }}
    >
      <div className="saModal" role="dialog" aria-modal="true" aria-label="重命名会话">
        <div className="saModalTitle">重命名会话</div>
        <input
          className="saRenameInput"
          value={draft}
          aria-label="会话名称"
          data-modal-autofocus
          disabled={renaming}
          onFocus={(event) => { event.target.select() }}
          onChange={(event) => { setDraft(event.target.value); setError(null) }}
          onCompositionStart={() => { composingRef.current = true }}
          onCompositionEnd={() => { composingRef.current = false }}
          onKeyDown={(event) => {
            if (event.key === 'Enter' && !composingRef.current) {
              event.preventDefault()
              confirm()
            }
            if (event.key === 'Escape' && !composingRef.current) {
              event.preventDefault()
              close()
            }
          }}
        />
        {error !== null ? <div className="saRenameError" role="alert">{error}</div> : null}
        <div className="saModalFooter">
          <button type="button" className="saButton" disabled={renaming} onClick={close}>取消</button>
          <button type="button" className="saButton saButtonPrimary" disabled={blocked} onClick={confirm}>
            重命名
          </button>
        </div>
      </div>
    </div>
  )
}

/** One row notice (the dsh `RowActionNotice` union, reduced to the kinds fr
 * can raise). */
export type RowNotice =
  | { readonly kind: 'archived', readonly sessionId: string }
  | { readonly kind: 'stoppedAndArchived', readonly sessionId: string }
  | { readonly kind: 'forkRequiresOpen', readonly sessionId: string }
  | { readonly kind: 'forkFailed', readonly sessionId: string, readonly reason: string }
  | { readonly kind: 'forkChildRenameFailed', readonly reason: string }
  | { readonly kind: 'sessionIdCopied' }
  | { readonly kind: 'sessionIdCopyFailed' }
  | { readonly kind: 'pinFailed' }
  | { readonly kind: 'unpinFailed' }
  | { readonly kind: 'archivedNotOpenable' }

/** One presented notice (what the toast renders). */
export interface PresentedNotice {
  readonly text: string
  readonly tone: 'plain' | 'success' | 'warning'
  readonly holdMs?: number
  readonly actions?: readonly { readonly label: string, readonly onClick: () => void }[]
}

/** The actions a notice's buttons run. */
export interface NoticeActions {
  readonly undoArchive: (sessionId: string) => void
  readonly showArchived: () => void
  readonly openForkSource: (sessionId: string) => void
}

/**
 * Present one notice (the dsh keyed `workspace.toast` presentations).
 * @param notice - the business notice.
 * @param dismiss - dismissal, run before any action.
 * @param actions - the row's notice actions.
 * @returns the text, tone, hold time, and buttons.
 */
export function presentNotice(
  notice: RowNotice,
  dismiss: () => void,
  actions: NoticeActions,
): PresentedNotice {
  switch (notice.kind) {
    case 'archived':
    case 'stoppedAndArchived':
      return {
        text: notice.kind === 'archived' ? '会话已归档，可' : '已停止并归档，可',
        tone: 'success',
        holdMs: 6000,
        actions: [
          { label: '撤销', onClick: () => { dismiss(); actions.undoArchive(notice.sessionId) } },
          { label: '筛选已归档会话', onClick: () => { dismiss(); actions.showArchived() } },
        ],
      }
    case 'forkRequiresOpen':
      return {
        text: '请先打开原会话完成迁移，再创建分支',
        tone: 'warning',
        holdMs: 6000,
        actions: [
          { label: '打开原会话', onClick: () => { dismiss(); actions.openForkSource(notice.sessionId) } },
        ],
      }
    case 'forkChildRenameFailed':
      // The branch exists; only the increased-title nicety failed (stored
      // forks already carry the source title via the replayed seed log).
      return {
        text: `分支已创建；子会话标题改名未生效（${notice.reason}）`,
        tone: 'warning',
        holdMs: 6000,
      }
    case 'forkFailed': {
      // WEB-16: a fork refusal is visible. The no-completed-turn refusal
      // (a blank or mid-turn session) gets its own wording; fr-web-api maps
      // both it and the boundary shape onto session/fork-unavailable, so
      // the code alone cannot separate them — the phrase is the fr-session
      // test-pinned discriminator. Warnings hold for 6s (the
      // forkRequiresOpen precedent), not the 2.6s default.
      const noTurn = notice.reason.includes('no completed turn to fork from')
      return {
        text: noTurn
          ? '该会话还没有可分支的已完成轮次，无法创建分支'
          : `分叉失败：${notice.reason}`,
        tone: 'warning',
        holdMs: 6000,
      }
    }
    case 'sessionIdCopied':
      return { text: 'Session ID 已复制', tone: 'success' }
    case 'sessionIdCopyFailed':
      return { text: '复制失败，请重试', tone: 'plain' }
    case 'pinFailed':
      return { text: '置顶失败，请稍后重试', tone: 'plain' }
    case 'unpinFailed':
      return { text: '取消置顶失败，请稍后重试', tone: 'plain' }
    case 'archivedNotOpenable':
      return { text: '已归档对话暂时无法查看，请取消归档后查看', tone: 'plain' }
  }
}
