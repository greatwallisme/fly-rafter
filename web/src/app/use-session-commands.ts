import { attachmentFailureText } from '../api/attachment-copy.ts'
import type { DraftRegistry } from '../api/drafts.ts'
import type { WebClient } from '../api/index.ts'
import { ApiError, clientTimeZone, createInteractionApi, createWebConnectionRpc, downloadSessionExport, randomUuid, saveExportBlob } from '../api/index.ts'
import type { ImageLimits } from '../api/prompt-attachments.ts'
import { browserImageEncoder, submitDrafts } from '../api/prompt-attachments.ts'
import { forkSession as forkSessionCall } from '../api/session-actions.ts'
import { displayTitleOf } from '../components/presentation.ts'
import type { AppStore } from '../state/app-store.ts'
import type { PendingSubmission } from '../state/submissions.ts'
import { replacePendingSubmission } from '../state/submissions.ts'
import { useCallback, useRef, useState } from 'react'

export interface useSessionCommandsInput {
  appStore: AppStore
  clientRef: import('react').MutableRefObject<WebClient | undefined>
  imageLimits: ImageLimits | undefined
  refreshSessions: () => Promise<void>
  registryRef: import('react').MutableRefObject<DraftRegistry | undefined>
  running: boolean
  scheduleRpc: import('../transport/rpc.ts').RpcCaller
  setDrafts: import('react').Dispatch<import('react').SetStateAction<readonly import('../api/drafts.ts').DraftAttachment[]>>
}

/** Session command actions: prompt submission, cancel, export, command line, and branching. */
export function useSessionCommands(input: useSessionCommandsInput) {
  const { appStore, clientRef, imageLimits, refreshSessions, registryRef, running, scheduleRpc, setDrafts } = input

  const [busyError, setBusyError] = useState<string | undefined>(undefined)
  const [prompting, setPrompting] = useState(false)
  const promptingRef = useRef(0)

  const submitPrompt = useCallback(async (text: string): Promise<boolean> => {
    const client = clientRef.current
    const sessionId = appStore.getSnapshot().sessions.selectedId
    if (client === undefined || sessionId === undefined || text.trim() === '') {
      if (registryRef.current?.drafts(sessionId ?? '').length !== 0) return false
    }
    if (client === undefined || sessionId === undefined) return false
    const registry = registryRef.current
    if (registry === undefined) return false
    const requestId = randomUuid()
    const owned = registry.claim(sessionId)
    const attachments = owned.map((draft) => draft.kind === 'image'
      ? { type: 'image' as const, value: { previewUrl: draft.previewUrl } }
      : (() => {
          const upload = registry.upload(draft.id)
          return upload?.status === 'ready'
            ? { type: 'file' as const, value: upload.file }
          : undefined
        })()).filter((item) => item !== undefined)
    const submission: PendingSubmission = {
      sessionId, requestId, text,
      placement: running ? 'queued' : 'transcript', attachments, drafts: owned,
    }
    replacePendingSubmission(submission, submission)
    promptingRef.current += 1
    setPrompting(owned.length > 0)
    try {
      const outcome = await submitDrafts(
        owned, text, registry, imageLimits, browserImageEncoder,
        (content) => client.sessions.prompt({
          requestId, sessionId, mode: 'queue',
          content: content as never, clientTimeZone: clientTimeZone(),
        }),
      )
      if (outcome.kind === 'success') return true
      registry.restore(owned)
      const message = outcome.kind === 'refused'
        ? attachmentFailureText({ kind: 'refusal', refusal: outcome.refusal }, imageLimits)
        : outcome.backend === undefined
          ? outcome.reason
          : attachmentFailureText(
              { kind: 'backend', code: outcome.backend.code, reason: outcome.backend.reason }, imageLimits,
            )
      if (appStore.getSnapshot().sessions.selectedId === sessionId) setBusyError(message)
      return false
    } catch (error) {
      registry.restore(owned)
      if (appStore.getSnapshot().sessions.selectedId === sessionId) {
        setBusyError(error instanceof ApiError ? `${error.code}: ${error.message}` : String(error))
      }
      return false
    } finally {
      replacePendingSubmission(submission, undefined)
      promptingRef.current = Math.max(0, promptingRef.current - 1)
      setPrompting(promptingRef.current > 0)
      setDrafts(registry.drafts(appStore.getSnapshot().sessions.selectedId ?? ''))
    }
  }, [appStore, clientRef, imageLimits, registryRef, running, setDrafts])

  const cancelRun = useCallback(async () => {
    const client = clientRef.current
    const sessionId = appStore.getSnapshot().sessions.selectedId
    if (client === undefined || sessionId === undefined) return
    try {
      await client.sessions.cancel({ sessionId })
    } catch (error) {
      const reason = error instanceof ApiError ? `${error.code}: ${error.message}` : String(error)
      appStore.toast(reason)
    }
  }, [appStore, clientRef])

  const exportSession = useCallback(async (sessionId: string) => {
    const outcome = await downloadSessionExport(sessionId)
    if (outcome.kind === 'failed') {
      appStore.toast(outcome.reason)
      return
    }
    saveExportBlob(outcome.filename, outcome.blob)
  }, [appStore])

  // One `commands.execute` line (the slash menu's submit path). The result
  // rides the unary reply: a matched line logs its lifecycle host-side, and
  // the Web-only `/export` starts the ZIP download from this client's own
  // request (dsh listens for `command/executed`; fr's reply already names the
  // outcome, so no extra event face exists).
  const executeCommandLine = useCallback(async (line: string) => {
    const client = clientRef.current
    const sessionId = appStore.getSnapshot().sessions.selectedId
    if (client === undefined || sessionId === undefined) return
    const rpc = createWebConnectionRpc()
    try {
      const interactions = createInteractionApi(rpc)
      const reply = await interactions.commandsExecute({ agentId: sessionId, line })
      if (reply === null) {
        appStore.toast(`未知或格式错误的命令：${line}`)
        return
      }
      const result = (reply as { readonly result?: { readonly kind?: string, readonly text?: string } }).result
      const name = line.trim().startsWith('/')
        ? line.trim().slice(1).split(/\s/u)[0]
        : line.trim()
      if (result?.kind === 'error') {
        appStore.toast(result.text ?? `/${name} 执行失败`)
        return
      }
      if (name === 'export' && result?.kind === 'success') {
        await exportSession(sessionId)
      } else if (name !== 'permission' && result?.text !== undefined && result.text !== '') {
        // The permission chip is a direct control (dsh PermissionSelect has no
        // success toast); its `/permission` command still reports errors above.
        appStore.toast(result.text)
      }
    } catch (error) {
      const reason = error instanceof ApiError ? `${error.code}: ${error.message}` : String(error)
      appStore.toast(reason)
    }
  }, [appStore, clientRef, exportSession])

  const branchAt = useCallback((endSeq: number) => {
    const sourceId = appStore.getSnapshot().sessions.selectedId
    if (sourceId === undefined) return
    const row = appStore.getSnapshot().sessions.rows.find((item) => item.sessionId === sourceId)
    void forkSessionCall(
      scheduleRpc,
      { sessionId: sourceId, atSeq: endSeq, allowMigration: false },
      row === undefined ? undefined : displayTitleOf(row.title, row.cwd, row.sessionId),
    ).then((childId) => {
      void refreshSessions().then(() => { appStore.selectSession(childId) })
    }).catch(() => {})
  }, [appStore, refreshSessions, scheduleRpc])

  return {
    branchAt,
    busyError,
    cancelRun,
    executeCommandLine,
    exportSession,
    prompting,
    promptingRef,
    setBusyError,
    setPrompting,
    submitPrompt,
  }
}
