import { agentPresetSelect } from '../api/agent-presets.ts'
import { attachmentFailureText, copyOf } from '../api/attachment-copy.ts'
import type { DraftRegistry } from '../api/drafts.ts'
import { browserDraftHost, createDraftRegistry } from '../api/drafts.ts'
import type { GoalViewValue, WebClient } from '../api/index.ts'
import { ApiError, clientTimeZone, createInteractionApi, createWebConnectionRpc, downloadSessionExport, randomUuid, saveExportBlob } from '../api/index.ts'
import type { ImageLimits } from '../api/prompt-attachments.ts'
import { browserImageEncoder, submitDrafts } from '../api/prompt-attachments.ts'
import { steerAll } from '../api/queue.ts'
import type { SessionSummaryRow } from '../api/rpc.ts'
import { callApi } from '../api/rpc.ts'
import { SessionForkError, copySessionId, forkSession as forkSessionCall, sessionArchive, sessionPin, sessionUnarchive, sessionUnpin } from '../api/session-actions.ts'
import type { RowMembership } from '../api/session-row-menu.tsx'
import { useRenameRequest, useRowNotice, useSessionRowMenu } from '../api/session-row-menu.tsx'
import { createFileUploadApi } from '../api/upload.ts'
import { useChatPreferences } from '../components/chat-preferences.ts'
import { displayTitleOf } from '../components/presentation.ts'
import type { RowActions } from '../components/session-actions/rows.tsx'
import { WebShortcuts, shortcutT } from '../components/shortcuts/ShortcutShell.tsx'
import type { ShortcutCommand } from '../components/shortcuts/types.ts'
import { appStore } from '../state/app-store.ts'
import { projectionStores } from '../state/projections.ts'
import type { PendingSubmission } from '../state/submissions.ts'
import { replacePendingSubmission } from '../state/submissions.ts'
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { isNewSessionShortcut } from './shortcuts.ts'

/** Parse one `imageLimits` projection value into the typed gate input.
 *
 * The wire document is the `fr-attachment` limits snapshot verbatim. A
 * partially shaped or absent value answers `undefined`, which means "no
 * local gate": the backend remains the authority and a guessed ceiling must
 * never refuse a file the host would accept.
 */
export function parseImageLimits(value: unknown): ImageLimits | undefined {
  if (typeof value !== 'object' || value === null) return undefined
  const record = value as Record<string, unknown>
  const number = (key: string): number | undefined => {
    const raw = record[key]
    return typeof raw === 'number' && Number.isSafeInteger(raw) && raw > 0 ? raw : undefined
  }
  const maxImageBytes = number('maxImageBytes')
  const maxImagesPerMessage = number('maxImagesPerMessage')
  const maxMessageImageBytes = number('maxMessageImageBytes')
  const maxImagePixels = number('maxImagePixels')
  const maxImageDimension = number('maxImageDimension')
  const mediaTypes = Array.isArray(record.mediaTypes)
    ? record.mediaTypes.filter((entry): entry is string => typeof entry === 'string')
    : undefined
  if (
    maxImageBytes === undefined
    || maxImagesPerMessage === undefined
    || maxMessageImageBytes === undefined
    || maxImagePixels === undefined
    || maxImageDimension === undefined
    || mediaTypes === undefined
  ) {
    return undefined
  }
  return { maxImageBytes, maxImagesPerMessage, maxMessageImageBytes, maxImagePixels, maxImageDimension, mediaTypes }
}

export interface useSessionActionsInput {
  clientRef: import("react").MutableRefObject<WebClient | undefined>
  composerInputRef: import("react").MutableRefObject<HTMLDivElement | null>
  connected: boolean
  created: boolean
  newSessionShortcut: import("../components/shortcuts/types.ts").ShortcutCatalogEntry | undefined
  presetOptions: readonly { readonly id: string; readonly name?: string; readonly description?: string; readonly isDefault?: boolean; }[] | undefined
  queueMutable: boolean
  refreshSessions: () => Promise<void>
  running: boolean
  scheduleRpc: import("../transport/rpc.ts").RpcCaller
  selectedId: string | undefined
  shortcuts: WebShortcuts
}

export function useSessionActions(input: useSessionActionsInput) {
  const { clientRef, composerInputRef, connected, created, newSessionShortcut, presetOptions, queueMutable, refreshSessions, running, scheduleRpc, selectedId, shortcuts } = input

  const [busyError, setBusyError] = useState<string | undefined>(undefined)

  const [drafts, setDrafts] = useState<readonly import('../api/drafts.ts').DraftAttachment[]>([])
  const registryRef = useRef<DraftRegistry | undefined>(undefined)

  const [registry, setRegistry] = useState<DraftRegistry | undefined>(undefined)

  const [prompting, setPrompting] = useState(false)
  const promptingRef = useRef(0)
  // The draft image preview (the sample's zoom-in thumbnail; W6-a).
  const [previewImage, setPreviewImage] = useState<string | undefined>(undefined)

  useEffect(() => {
    setDrafts(registryRef.current?.drafts(selectedId ?? '') ?? [])
  }, [selectedId])

  const [stagedPreset, setStagedPreset] = useState<string | undefined>(undefined)
  const preferences = useChatPreferences()
  useEffect(() => {
    if (!preferences.codingView && ['ptc', 'minimal'].includes(stagedPreset ?? '')) setStagedPreset(undefined)
  }, [preferences.codingView, stagedPreset])
  const visiblePresetOptions = useMemo(() => presetOptions?.filter(preset => preferences.codingView || !['ptc', 'minimal'].includes(preset.id)), [presetOptions, preferences.codingView])
  const pickStagedPreset = useCallback((presetId: string) => {
    // The dsh seat-store applies the pick to the selected blank session
    // (agentPresets.select); with no session selected it stages the next
    // New Session instead.
    const selected = appStore.getSnapshot().sessions.selectedId
    if (selected !== undefined) {
      void agentPresetSelect(scheduleRpc, selected, presetId)
        .then(() => { appStore.toast(`会话 preset 已切换：${presetId}`) })
        .catch((error: unknown) => {
          appStore.toast(error instanceof Error ? error.message : String(error))
        })
      return
    }
    setStagedPreset(presetId)
    appStore.toast(`新会话将使用 preset：${presetId}`)
  }, [scheduleRpc])

  const newSession = useCallback(async (agentPreset?: string) => {
    const client = clientRef.current
    if (client === undefined) return
    // The hero seat's staged composition (D64) is the default the button
    // consumes; an explicit argument (none left post-D64) still wins.
    const composed = agentPreset ?? stagedPreset
    try {
      const createdSession = await client.sessions.create(
        composed === undefined ? {} : { agentPreset: composed },
      )
      // The pick is consumed only once the compose succeeded (a failed
      // create keeps it for the retry).
      setStagedPreset(undefined)
      const sessionId = typeof createdSession.sessionId === 'string'
        ? createdSession.sessionId
        : undefined
      if (sessionId !== undefined) {
        appStore.selectSession(sessionId)
        await refreshSessions()
      }
    } catch (error) {
      const reason = error instanceof ApiError ? `${error.code}: ${error.message}` : String(error)
      appStore.toast(reason)
    }
  }, [refreshSessions, stagedPreset])

  useEffect(() => shortcuts.install(), [shortcuts])

  // Configurable commands share the catalog, conflict validation and keyboard dispatcher.
  useEffect(() => {
    const commands: ShortcutCommand[] = [
      {
        id: 'shortcuts.open' as ShortcutCommand['id'],
        label: () => shortcutT('open'), aliases: ['shortcuts', 'keyboard shortcuts'],
        defaults: { 'web:linux': { code: 'Slash', modifiers: ['primary'] }, 'web:macos': { code: 'Slash', modifiers: ['primary'] }, 'web:windows': { code: 'Slash', modifiers: ['primary'] } },
        regions: ['page', 'editable', 'terminal'], modals: ['settings', 'shortcuts'],
        resolve: ({ modal }) => modal !== null && modal !== 'settings' && modal !== 'shortcuts'
          ? { status: 'blocked', reason: 'modal' }
          : { status: 'handled', run: () => { shortcuts.store.actions.open() } },
      },
      {
        id: 'session.new' as ShortcutCommand['id'],
        label: () => '新会话', aliases: ['new session'],
        defaults: { 'web:macos': { code: 'KeyN', modifiers: ['primary', 'alt'] }, 'web:windows': { code: 'KeyN', modifiers: ['primary', 'alt'] } },
        regions: ['page', 'editable'], modals: [],
        resolve: () => ({ status: 'handled', run: () => { void newSession() } }),
      },
    ]
    const disposals = commands.map(command => shortcuts.register(command))
    return () => { for (const dispose of disposals) dispose() }
  }, [shortcuts, newSession])

  // The ⌘N / Ctrl+N global shortcut (A2, the dsh `session.new` command,
  // `KeyN` + primary — web adds alt but the plain chord is the documented
  // one). Fires only outside a text field so typing "n" with a modifier into
  // the composer keeps working; the new-session button carries the same chord
  // visually.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent): void => {
      if (isNewSessionShortcut(event) && newSessionShortcut === undefined) {
        event.preventDefault()
        void newSession()
        return
      }
      if (event.key !== 'Enter' || !(event.metaKey || event.ctrlKey) || event.shiftKey || event.altKey) return
      const owner = event.target instanceof Node ? appStore.getSnapshot().sessions.selectedId : undefined
      if (owner === undefined || !(event.target instanceof HTMLElement)
        || event.target.closest('#composerInput') === null) return
      const input = composerInputRef.current
      if (input !== null && input.innerText.trim() !== '') return
      if (!running || !queueMutable) return
      event.preventDefault()
      void (async () => {
        const inbox = projectionStores.store(owner).get('inbox') as { 'next-turn'?: readonly { id: string }[] } | undefined
        const queued = inbox?.['next-turn'] ?? []
        await steerAll(scheduleRpc, owner, queued.map((item) => item.id)).catch(() => {
          appStore.toast('插话发送失败，请重试。')
        })
      })()
    }
    document.addEventListener('keydown', onKeyDown)
    return () => { document.removeEventListener('keydown', onKeyDown) }
  }, [newSession, scheduleRpc, running, queueMutable, newSessionShortcut])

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
  }), [scheduleRpc, refreshSessions])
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
  }), [scheduleRpc, refreshSessions, rowNotice, rename])

  const rowMenu = useSessionRowMenu(
    (_row: SessionSummaryRow, membership: RowMembership) => ({
      pinned: membership.pinned,
      archived: membership.archived,
      forkAllowed: true,
    }),
    rowActions,
  )

  useEffect(() => {
    const client = clientRef.current
    if (client === undefined) return
    const uploadApi = createFileUploadApi(createWebConnectionRpc())
    const registry = createDraftRegistry(
      uploadApi,
      browserDraftHost,
      // `drafts()` answers a fresh array every notification, so this one
      // state set both refreshes the rail and re-reads each upload's live
      // state through the seat below.
      () => { setDrafts(registry.drafts(appStore.getSnapshot().sessions.selectedId ?? '')) },
    )
    registryRef.current = registry
    setRegistry(registry)
    return () => {
      registry.dispose()
      registryRef.current = undefined
      setRegistry(undefined)
      setDrafts([])
    }
  }, [created])

  const [imageLimits, setImageLimits] = useState<ImageLimits | undefined>(undefined)
  useEffect(() => {
    const client = clientRef.current
    if (!created || client === undefined) return
    const controller = new AbortController()
    void (async () => {
      try {
        const raw = await callApi<unknown>(createWebConnectionRpc(), 'fileUploads/limits', {}, controller.signal)
        if (!controller.signal.aborted) setImageLimits(parseImageLimits(raw))
      } catch {
        // An unreachable limits face leaves the gate open: the backend is
        // the authority and a local refusal on guessed numbers is worse.
      }
    })()
    return () => { controller.abort() }
  }, [created])

  const addFiles = useCallback((files: readonly File[]) => {
    const registry = registryRef.current
    const sessionId = appStore.getSnapshot().sessions.selectedId
    if (registry === undefined || sessionId === undefined) return
    const added = registry.addFiles(sessionId, files)
    setDrafts(registry.drafts(sessionId))
    void added
  }, [])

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
  }, [imageLimits, running])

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
  }, [])

  const [goalLive, setGoalLive] = useState<{
    goal: GoalViewValue | null | undefined
    activation: 'armed' | 'disarmed' | undefined
  }>({ goal: undefined, activation: undefined })
  const refreshGoalLive = useCallback(async (sessionId: string): Promise<void> => {
    const client = clientRef.current
    if (client === undefined) return
    try {
      const reply = await client.interactions.goalsGet({ agentId: sessionId })
      setGoalLive({ goal: reply.goal, activation: reply.goal?.activation })
    } catch {
      // The live read is advisory: a refusal leaves the current snapshot
      // unchanged (the dsh activation-source catch arm).
    }
  }, [])
  useEffect(() => {
    if (selectedId !== undefined && connected) void refreshGoalLive(selectedId)
  }, [selectedId, connected, refreshGoalLive])

  // The `goal/activation-changed` subscription: the registry routes the row
  // to the timeline sink; this consumer refreshes the activation badge in
  // place (the dsh activation-source onActivation arm).
  useEffect(() => {
    const client = clientRef.current
    if (!created || client === undefined) return
    client.setTimelineSink((event, args) => {
      if (event !== 'goal/activation-changed') return
      const payload = args[0] as
        | { sessionId?: string, goal?: { id: string, revision: number, activation: 'armed' | 'disarmed' } }
        | undefined
      if (payload === undefined || payload.sessionId !== appStore.getSnapshot().sessions.selectedId) return
      // The dsh GoalDock gate: the edge overlays only the exact goal
      // identity it names; a mismatch (a newer revision from another
      // mutator) leaves the badge undefined until the next live read.
      setGoalLive((current) => {
        if (payload.goal === undefined) {
          // The clear edge: the badge clears and the durable value follows
          // (the next create re-reads through refreshGoalLive).
          return { goal: null, activation: undefined }
        }
        const matches = current.goal?.id === payload.goal.id
          && current.goal?.revision === payload.goal.revision
        return matches
          ? { goal: current.goal, activation: payload.goal.activation }
          : { goal: current.goal, activation: undefined }
      })
      // A clear (or a mismatched edge) re-reads the live value so a fresh
      // create is not missed until the next selection change.
      if (payload.goal === undefined) {
        const sessionId = appStore.getSnapshot().sessions.selectedId
        if (sessionId !== undefined) void refreshGoalLive(sessionId)
      }
    })
    return () => { client.setTimelineSink(undefined) }
  }, [created])

  const exportSession = useCallback(async (sessionId: string) => {
    const outcome = await downloadSessionExport(sessionId)
    if (outcome.kind === 'failed') {
      appStore.toast(outcome.reason)
      return
    }
    saveExportBlob(outcome.filename, outcome.blob)
  }, [])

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
      } else if (result?.text !== undefined && result.text !== '') {
        appStore.toast(result.text)
      }
    } catch (error) {
      const reason = error instanceof ApiError ? `${error.code}: ${error.message}` : String(error)
      appStore.toast(reason)
    }
  }, [exportSession])

  const attachmentSeat = selectedId === undefined || registry === undefined
    ? undefined
    : {
        registry,
        drafts,
        upload: (id: string) => registry.upload(id),
        limits: imageLimits,
        onAddFiles: addFiles,
        onRemove: (id: string) => {
          registry.remove(id)
          setDrafts(registry.drafts(selectedId))
        },
        onRetry: (id: string) => {
          registry.retry(id)
          setDrafts(registry.drafts(selectedId))
        },
        onDirectoryRefused: () => { appStore.toast(copyOf('attachment.directoryDesktopOnly')) },
        onPreview: (url: string) => { setPreviewImage(url) },
      }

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
  }, [scheduleRpc, refreshSessions])

  return {
    addFiles,
    attachmentSeat,
    branchAt,
    busyError,
    cancelRun,
    drafts,
    executeCommandLine,
    exportSession,
    goalLive,
    imageLimits,
    newSession,
    noticeActions,
    pickStagedPreset,
    preferences,
    previewImage,
    prompting,
    promptingRef,
    refreshGoalLive,
    registry,
    registryRef,
    rename,
    rowActions,
    rowMenu,
    rowNotice,
    setBusyError,
    setDrafts,
    setGoalLive,
    setImageLimits,
    setPreviewImage,
    setPrompting,
    setRegistry,
    setStagedPreset,
    stagedPreset,
    submitPrompt,
    visiblePresetOptions,
  }
}
