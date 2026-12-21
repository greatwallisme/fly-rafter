import type { SessionSummaryRow } from '../api/rpc.ts'
import type { RowMembership } from '../api/session-row-menu.tsx'
import { useRenameRequest, useRowNotice, useSessionRowMenu } from '../api/session-row-menu.tsx'
import { SessionForkError, copySessionId, forkSession as forkSessionCall, sessionArchive, sessionPin, sessionUnarchive, sessionUnpin } from '../api/session-actions.ts'
import { displayTitleOf } from '../components/presentation.ts'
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
        .then(() => { void refreshSessions() })
        .catch(() => { rowNotice.raise({ kind: 'pinFailed' }) })
    },
    unpinSession: (sessionId: string) => {
      void sessionUnpin(scheduleRpc, sessionId)
        .then(() => { void refreshSessions() })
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
          void refreshSessions()
        })
        .catch((reason: unknown) => {
          appStore.toast(reason instanceof Error ? reason.message : String(reason))
        })
    },
    unarchiveSession: (sessionId: string) => {
      void sessionUnarchive(scheduleRpc, sessionId)
        .then(() => { void refreshSessions() })
        .catch((reason: unknown) => {
          appStore.toast(reason instanceof Error ? reason.message : String(reason))
        })
    },
    forkSession: (sessionId: string) => {
      const row = appStore.getSnapshot().sessions.rows.find((item) => item.sessionId === sessionId)
      void forkSessionCall(
        scheduleRpc,
        { sessionId, allowMigration: false },
        row === undefined ? undefined : displayTitleOf(row.title, row.cwd, row.sessionId),
      ).then(() => {
        // The child arrives through the Host list beside its source; the
        // selection stays on the source (the dsh `forkSession` leaves the
        // child unselected).
        void refreshSessions()
      }).catch((reason: unknown) => {
        // Only the migration gate reaches the UI in dsh; fr's v4-only world
        // never produces it, so every fork failure stays silent (the dsh
        // `apply.client.spec` three-shape silence).
        if (reason instanceof SessionForkError
          && reason.rpcError.code === 'session/migration-required') {
          rowNotice.raise({ kind: 'forkRequiresOpen', sessionId })
        }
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
  }), [appStore, scheduleRpc, refreshSessions, rowNotice, rename])

  const rowMenu = useSessionRowMenu(
    (_row: SessionSummaryRow, membership: RowMembership) => ({
      pinned: membership.pinned,
      archived: membership.archived,
      forkAllowed: true,
    }),
    rowActions,
  )

  return { noticeActions, rename, rowActions, rowMenu, rowNotice }
}
