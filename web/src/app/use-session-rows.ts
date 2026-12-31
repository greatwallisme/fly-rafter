import type { SessionSummaryRow } from '../api/rpc.ts'
import type { RowMembership } from '../api/session-row-menu.tsx'
import { useRenameRequest, useRowNotice, useSessionRowMenu } from '../api/session-row-menu.tsx'
import { ForkChildRenameError, SessionForkError, copySessionId, forkSession as forkSessionCall, sessionArchive, sessionPin, sessionUnarchive, sessionUnpin } from '../api/session-actions.ts'
import { sessionRowTitleOf } from '../components/presentation.ts'
import { sessionStatusMark } from '../api/session-status.ts'
import { notifyWorkspaceChanged } from '../api/workspace-events.ts'
import type { RowActions } from '../components/session-actions/rows.tsx'
import type { AppStore } from '../state/app-store.ts'
import { useMemo } from 'react'

export interface useSessionRowsInput {
  appStore: AppStore
  refreshSessions: () => Promise<void>
  scheduleRpc: import('../transport/rpc.ts').RpcCaller
}

/** Session row actions, notices, rename request, and row menu. */
export function useSessionRows(input: useSessionRowsInput) {
  const { appStore, refreshSessions, scheduleRpc } = input

  const noticeActions = useMemo(() => ({
    undoArchive: (sessionId: string) => {
      void sessionUnarchive(scheduleRpc, sessionId)
        .then(() => refreshSessions())
        .catch(() => { appStore.toast('取消归档失败，请稍后重试') })
    },
    showArchived: () => { appStore.toast('已归档会话在分组中隐藏') },
    openForkSource: (sessionId: string) => {
      const row = appStore.getSnapshot().sessions.rows.find((item) => item.sessionId === sessionId)
      if (row === undefined) {
        appStore.toast('已归档对话暂时无法查看，请取消归档后查看')
        return
      }
      appStore.selectSession(sessionId)
    },
  }), [appStore, scheduleRpc, refreshSessions])
  const rowNotice = useRowNotice(noticeActions, (presented) => {
    appStore.toast(presented.text, presented.holdMs)
  })
  const rename = useRenameRequest()

  const rowActions = useMemo<RowActions>(() => ({
    pinSession: (sessionId: string) => {
      void sessionPin(scheduleRpc, sessionId)
        .then(() => { notifyWorkspaceChanged(); void refreshSessions() })
        .catch(() => { rowNotice.raise({ kind: 'pinFailed' }) })
    },
    unpinSession: (sessionId: string) => {
      void sessionUnpin(scheduleRpc, sessionId)
        .then(() => { notifyWorkspaceChanged(); void refreshSessions() })
        .catch(() => { rowNotice.raise({ kind: 'unpinFailed' }) })
    },
    archiveSession: (sessionId: string) => {
      // fr's provider-less registry never refuses for running work, so the
      // archive is direct (no stop-and-archive confirmation).
      void sessionArchive(scheduleRpc, sessionId)
        .then(() => {
          rowNotice.raise({ kind: 'archived', sessionId })
          if (appStore.getSnapshot().sessions.selectedId === sessionId) {
            appStore.selectSession(undefined)
          }
          notifyWorkspaceChanged()
          void refreshSessions()
        })
        .catch((reason: unknown) => {
          appStore.toast(reason instanceof Error ? reason.message : String(reason))
        })
    },
    unarchiveSession: (sessionId: string) => {
      void sessionUnarchive(scheduleRpc, sessionId)
        .then(() => { notifyWorkspaceChanged(); void refreshSessions() })
        .catch((reason: unknown) => {
          appStore.toast(reason instanceof Error ? reason.message : String(reason))
        })
    },
    forkSession: (sessionId: string) => {
      const row = appStore.getSnapshot().sessions.rows.find((item) => item.sessionId === sessionId)
      // The child's durable title increases the source's row title (the
      // ui-workspace rule): an untitled source yields `未命名 (1)`, never the
      // cwd basename (WEB-14 on fork children).
      void forkSessionCall(
        scheduleRpc,
        { sessionId, allowMigration: false },
        row === undefined ? undefined : sessionRowTitleOf(row),
      ).then(() => {
        // The child arrives through the Host list beside its source; the
        // selection stays on the source (the dsh `forkSession` leaves the
        // child unselected).
        notifyWorkspaceChanged()
        void refreshSessions()
      }).catch((reason: unknown) => {
        // The child-title rename failing is not the fork failing: the branch
        // exists, so the list still refreshes and the toast names the real
        // failure (WEB-16).
        if (reason instanceof ForkChildRenameError) {
          void refreshSessions()
          rowNotice.raise({ kind: 'forkChildRenameFailed', reason: reason.rpcError.message })
          return
        }
        // Only the migration gate keeps its dedicated dsh-shaped notice; the
        // review requires every other fork refusal to be visible (PRD 19.2
        // 条 154 records the deviation from the dsh three-shape silence).
        if (reason instanceof SessionForkError
          && reason.rpcError.code === 'session/migration-required') {
          rowNotice.raise({ kind: 'forkRequiresOpen', sessionId })
          return
        }
        const detail = reason instanceof SessionForkError
          ? reason.rpcError.message
          : reason instanceof Error
            ? reason.message
            : String(reason)
        rowNotice.raise({ kind: 'forkFailed', sessionId, reason: detail })
      })
    },
    copySessionId: (sessionId: string) => {
      void copySessionId(sessionId).then((copied) => {
        rowNotice.raise({ kind: copied ? 'sessionIdCopied' : 'sessionIdCopyFailed' })
      })
    },
    requestSessionRename: (sessionId: string, currentTitle: string) => {
      rename.open(sessionId, currentTitle)
    },
    markSessionRead: (sessionId: string, unread: boolean) => {
      const record = appStore.getSnapshot().reading.items[sessionId]
      const action = unread
        ? { type: 'unread' as const }
        : { type: 'read' as const, throughTurn: record?.completedTurn ?? 0 }
      void sessionStatusMark(scheduleRpc, sessionId, action).catch(() => {
        appStore.toast('读取状态更新失败')
      })
    },
  }), [appStore, scheduleRpc, refreshSessions, rowNotice, rename])

  const rowMenu = useSessionRowMenu(
    (row: SessionSummaryRow, membership: RowMembership) => {
      const snapshot = appStore.getSnapshot()
      const record = snapshot.reading.items[row.sessionId]
      const completionUnread = record !== undefined
        && (record.manualUnread || record.completedTurn > record.readTurn)
      return {
        pinned: membership.pinned,
        archived: membership.archived,
        forkAllowed: true,
        completionUnread,
        readingReady: snapshot.reading.ready,
      }
    },
    rowActions,
  )

  return { noticeActions, rename, rowActions, rowMenu, rowNotice }
}
