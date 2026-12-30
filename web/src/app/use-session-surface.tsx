import { copyOf } from '../api/attachment-copy.ts'
import { unavailableError } from '../api/errors.ts'
import { messageFeedbackControllers } from '../api/feedback-controller.ts'
import type { WebClient } from '../api/index.ts'
import { ApiError, sessionAddressOf } from '../api/index.ts'
import { selectSessionModel } from '../api/model-directory.ts'
import { sidechatFork } from '../api/session-actions.ts'
import { refreshSessionProjections } from '../api/projection-refresh.ts'
import type { SessionSummaryRow } from '../api/rpc.ts'
import { writeClipboardText } from '../api/session-actions.ts'
import { walkOlderPage } from '../api/history-walk.ts'
import { TurnDeliverablesCards } from '../components/DeliverablesCard.tsx'
import { MessageFeedbackActions, useFeedbackSurface } from '../components/FeedbackActions.tsx'
import type { SidebarPanel } from '../components/Sidebar.tsx'
import type { ReadOnlyReason } from '../components/SubagentLineage.tsx'
import { useAttachmentIntake } from '../components/attachment-intake.ts'
import { useComposerBase, useComposerBaseActions } from '../components/composer-base/ComposerBase.tsx'
import { changesReviewTab } from '../components/deliverables/review-definition.ts'
import { PlanCards } from '../components/plan/PlanCards.tsx'
import { DOCUMENT_KIND, PLAN_KIND } from '../components/rightdock/RightDock.tsx'
import { useSlashSurfaces } from '../components/slash/use-slash.ts'
import type { AppStore } from '../state/app-store.ts'
import { useProjection } from '../state/hooks.ts'
import type { JSX } from 'react'
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { deriveConversationPhase, deriveHeaderTitles, deriveTimelineView, readOnlyReasonOf } from '../session/timeline-view-model.ts'

/** The plan projection hook binding for the composer seat (the W3-c value
 * source: the per-session store's `plan` client view). */
function usePlanProjection(sessionId: string | undefined): { active: boolean, pending: boolean } | undefined {
  const value = useProjection(sessionId, 'plan')
  if (
    typeof value === 'object' && value !== null
    && typeof (value as Record<string, unknown>).active === 'boolean'
    && typeof (value as Record<string, unknown>).pending === 'boolean'
  ) {
    return value as { active: boolean, pending: boolean }
  }
  return undefined
}

export interface useSessionSurfaceInput {
  appStore: AppStore
  activateDockSession: (sessionId: string) => void
  addFiles: (files: readonly File[]) => void
  clientRef: import("react").MutableRefObject<WebClient | undefined>
  composerInputRef: import("react").MutableRefObject<HTMLDivElement | null>
  conversationTab: string
  created: boolean
  executeCommandLine: (line: string) => Promise<void>
  imageResolver: import("../components/image-resolver.ts").ImageResolver
  panel: SidebarPanel
  prompting: boolean
  scheduleRpc: import("../transport/rpc.ts").RpcCaller
  selectedId: string | undefined
  selectedRow: SessionSummaryRow | undefined
  setPendingDockTab: import("react").Dispatch<import("react").SetStateAction<{ kind: string; contentId: string; title: string; initialIndex?: number; } | undefined>>
  state: import("../state/app-store.ts").AppState
}

export function useSessionSurface(input: useSessionSurfaceInput) {
  const { appStore, activateDockSession, addFiles, clientRef, composerInputRef, conversationTab, created, executeCommandLine, imageResolver, panel, prompting, scheduleRpc, selectedId, selectedRow, setPendingDockTab, state } = input

  const selectedTimeline = state.timelines[selectedId ?? ''] ?? {
    events: [],
    cursor: 0,
    hasMore: false,
    assistant: [],
    terminal: undefined,
  }
  // The conversation phase (dsh `conversationPhase`, snapshot.ts): a session
  // is `blank` until its first turn. fr's session summary lists config
  // records (agent-preset/permission/sandbox/approval) that are NOT turns,
  // so the old `events.length === 0` test never held for a fresh session and
  // the hero group was skipped (D41). The hero renders while the selected
  // session has no conversation event and nothing is running; a trajectory
  // tab keeps its own view. The `blank` listSummary field is consumed by the
  // sidebar row title (`sessionRowTitleOf`'s 新会话 arm); fr's
  // `session.list` still hardcodes false (the dsh cold cache-miss default),
  // so the real evidence here is the loaded timeline's conversation events
  // (a windowed snapshot may start mid-turn and omit `turn/start`).
  const sessionRunning = state.sessions.rows.find((row) => row.sessionId === selectedId)?.running === true
  const { hasTurn, phase, hero } = deriveConversationPhase(
    panel,
    selectedTimeline.events,
    selectedTimeline.assistant.length,
    sessionRunning,
  )

  const timelineView = useMemo(() => deriveTimelineView(selectedTimeline), [selectedTimeline])
  const { turnDeliverables, turnProducedPaths, submittedPlans, plansByTurn, statsFallback } = timelineView
  const openFile = useCallback((path: string) => {
    if (selectedId !== undefined) activateDockSession(selectedId)
    setPendingDockTab({ kind: DOCUMENT_KIND, contentId: `file:${path}`, title: path.split('/').at(-1) ?? path })
  }, [selectedId])

  // The one older-page walk for every surface (chat seat and trajectory
  // pane alike): one synchronous in-flight ref guards it — the state flag
  // alone updates a tick late, so a same-frame double click would pass both
  // closure checks and walk the same page twice. The walk applies only
  // while its base still matches: a follow snapshot that re-based the
  // timeline mid-flight owns the state, and the stale response is dropped
  // instead of overwriting the newer snapshot's hasMore (WEB-04 review).
  const loadOlderInFlight = useRef(false)
  const loadOlderTrajectory = useCallback(async (): Promise<boolean> => {
    if (selectedId === undefined || !selectedTimeline.hasMore) return false
    if (loadOlderInFlight.current) return false
    const row = state.sessions.rows.find((candidate) => candidate.sessionId === selectedId)
    const address = row === undefined ? { kind: 'session' as const, sessionId: selectedId } : sessionAddressOf(row)
    const firstSeq = selectedTimeline.events[0]?.seq
    loadOlderInFlight.current = true
    try {
      const page = await walkOlderPage({ address, cursor: selectedTimeline.cursor, firstSeq })
      if (page === undefined) return false
      if (appStore.timeline(selectedId).events[0]?.seq !== firstSeq) return false
      appStore.prependEarlier(selectedId, page.events, page.hasMore)
      return true
    } catch (error) {
      const reason = error instanceof ApiError ? `${error.code}: ${error.message}` : String(error)
      appStore.toast(`更早的历史加载失败：${reason}`)
      return false
    } finally {
      loadOlderInFlight.current = false
    }
  }, [appStore, selectedId, selectedTimeline.hasMore, selectedTimeline.cursor, selectedTimeline.events, state.sessions.rows])

  // The Chat load-earlier seat (the dsh `use-chat-navigation.loadEarlier`).
  // The pending state records the session that owns the walk: a page in
  // flight for session A must not render session B's seat as loading (WEB-04
  // review) — the seat reads pending only for its own session.
  const [loadEarlierSession, setLoadEarlierSession] = useState<string | null>(null)
  const loadEarlier = useCallback(async (): Promise<boolean> => {
    if (selectedId === undefined) return false
    setLoadEarlierSession(selectedId)
    try {
      return await loadOlderTrajectory()
    } finally {
      setLoadEarlierSession(null)
    }
  }, [loadOlderTrajectory, selectedId])

  const openPlan = useCallback((callId: string) => {
    if (selectedId !== undefined) activateDockSession(selectedId)
    setPendingDockTab({ kind: PLAN_KIND, contentId: `plan:${callId}`, title: '计划' })
  }, [selectedId])
  const openReview = useCallback((changesSeq: number, turn: number, index: number) => {
    if (selectedId === undefined) return
    activateDockSession(selectedId)
    setPendingDockTab(changesReviewTab(selectedId, changesSeq, turn, index))
  }, [selectedId])
  const turnFoot = useCallback((turn: number): JSX.Element | null => {
    if (selectedId === undefined) return null
    const deliverables = turnDeliverables.get(turn)
    const plans = plansByTurn.get(turn)
    if (deliverables === undefined && plans === undefined) return null
    return (
      <>
        {plans === undefined ? null : <PlanCards plans={plans} openPlan={openPlan} />}
        {deliverables === undefined ? null : <TurnDeliverablesCards sessionId={selectedId} cwd={state.sessions.rows.find(row => row.sessionId === selectedId)?.cwd} openReview={openReview} deliverables={deliverables} />}
      </>
    )
  }, [selectedId, turnDeliverables, plansByTurn, openPlan, openReview, state.sessions.rows])

  const feedbackController = selectedId === undefined
    ? undefined
    : messageFeedbackControllers.for(selectedId, scheduleRpc)
  const feedback = useFeedbackSurface(feedbackController)
  const messageActions = useMemo(() => ({
    // The per-message copy action (the dsh `MessageIconActions` copy): write the
    // row's plain text to the clipboard. dsh swaps the icon to a check for one
    // second; fr's shared icon row keeps the copy glyph and raises a toast, the
    // same success surface the session-id copy uses. Absent clipboard API
    // leaves the write inert (no fabricated success).
    onCopy: (text: string) => {
      void writeClipboardText(text).then((copied) => {
        if (copied) appStore.toast('已复制')
      })
    },
    feedback: (messageId: string): JSX.Element | null => feedbackController === undefined
      ? null
      : (
          <MessageFeedbackActions
            messageId={messageId}
            controller={feedbackController}
            openDialog={feedback.openDialog}
          />
        ),
  }), [appStore, feedbackController, feedback.openDialog])
  // The live folded title (the `title` projection's view half, a string). It
  // outranks the list row's snapshot so an auto-titled session (the title
  // service folds `session/title` after the first turn) updates the header and
  // the row without a re-list; a session that has folded no title yet yields
  // to the row's chain (which itself falls back to cwd, then id).
  const titleProjection = useProjection(selectedId, 'title')
  const liveTitle = typeof titleProjection === 'string' ? titleProjection : undefined
  // The header lineage (W5-e-0b): the display-title chain over the selected
  // row; a subagent child resolves its parent's title from the same list.
  const { headerTitle, headerParent, headerParentTitle } = deriveHeaderTitles(
    selectedRow,
    selectedId,
    liveTitle,
    state.sessions.rows,
  )

  const readOnlyReason: ReadOnlyReason | undefined = readOnlyReasonOf(
    selectedRow,
    useProjection(selectedRow?.origin === 'subagent' ? selectedId : undefined, 'subagent'),
  )
  const loadQueueImage = useCallback(async (attachment: import('../components/AssistantMarkdown.tsx').ImageAttachment) => {
    const deadline = Date.now() + 30_000
    while (Date.now() < deadline) {
      const url = imageResolver.loadImage(attachment)
      if (url !== undefined) return url
      await new Promise((resolve) => { setTimeout(resolve, 50) })
    }
    throw unavailableError('排队图片读取失败')
  }, [imageResolver])

  const convScrollRef = useRef<HTMLDivElement | null>(null)
  const followTailRef = useRef(true)
  const [followingTail, setFollowingTail] = useState(true)
  useEffect(() => {
    if (hero || conversationTab !== 'chat' || panel !== 'chat') return
    const node = convScrollRef.current
    if (node === null) return
    followTailRef.current = true
    const atTail = (): boolean => {
      const floor = Math.max(0, node.scrollHeight - node.clientHeight)
      return Math.abs(floor - node.scrollTop) <= 25
    }
    const onScroll = (): void => {
      followTailRef.current = atTail()
      setFollowingTail(followTailRef.current)
    }
    // Growth keeps the tail pinned while following (the dsh follow arm); a
    // reader who scrolled away is left where they are.
    const onGrow = (): void => {
      if (followTailRef.current) node.scrollTop = node.scrollHeight
      onScroll()
    }
    onScroll()
    node.addEventListener('scroll', onScroll, { passive: true })
    const mutation = typeof MutationObserver === 'undefined'
      ? undefined
      : new MutationObserver(onGrow)
    mutation?.observe(node, { childList: true, characterData: true, subtree: true })
    return () => {
      node.removeEventListener('scroll', onScroll)
      mutation?.disconnect()
    }
  }, [hero, conversationTab, panel, selectedId])
  const returnToBottom = useCallback((): void => {
    const node = convScrollRef.current
    if (node !== null) node.scrollTop = node.scrollHeight
  }, [])
  const forkSide = useCallback(async (): Promise<void> => {
    const sourceId = appStore.getSnapshot().sessions.selectedId
    if (sourceId === undefined) return
    try {
      const childId = await sidechatFork(scheduleRpc, sourceId)
      appStore.selectSession(childId)
    } catch (error) {
      appStore.toast(error instanceof Error ? error.message : String(error))
    }
  }, [appStore, scheduleRpc])
  const slash = useSlashSurfaces({
    created,
    inputRef: composerInputRef,
    readOnly: readOnlyReason !== undefined,
    executeCommandLine,
    forkSide,
  })
  // A forwarded `commands/change` frame drops the warm command catalogue (the
  // dsh `directory.invalidateAll`); the next `/` menu re-reads it.
  useEffect(() => {
    const client = clientRef.current
    if (!created || client === undefined) return
    return client.events.subscribe('commands/change', () => { slash.invalidateCommands(false) })
  }, [created, slash.invalidateCommands])
  // Forward the selected session's durable `modelSelection` projection (its
  // `{lastUsed, next}` view) into the `/model` directory so the popup parks on
  // the value the host actually uses (dsh `ModelDirectory.syncInputs`).
  const modelSelection = useProjection(selectedId, 'modelSelection')
  // The session's running agent preset (the 9g header chip read; the dsh
  // `AgentPresetLabel` projectionValues.agentPreset arm).
  const sessionPresetValue = useProjection(selectedId, 'agentPreset')
  const sessionPreset = typeof sessionPresetValue === 'string' && sessionPresetValue !== ''
    ? sessionPresetValue
    : undefined
  // The header's secondary label is the AGENT PRESET name (dsh
  // `presetStandardName` = `Standard mode`), NOT the permission mode — the
  // permission mode (Workspace Write) is the composer chip. A session running
  // the default `standard` preset (or an absent preset projection) shows
  // `Standard mode`; any other preset shows its display name.
  const headerMode = sessionPreset === undefined || sessionPreset === 'standard'
    ? 'Standard mode'
    : sessionPreset
  // The plan projection feeds the composer's plan chip. It must be called
  // unconditionally at the component top: a hook inside the composer's JSX
  // would only run while the chat panel is mounted, so switching to settings
  // (or terminal) renders fewer hooks than the previous pass and React throws
  // `Rendered fewer hooks than expected` (the real defect this lane caught).
  const planProjection = usePlanProjection(selectedId)
  // The composer base controls (LEDGER H1/H7): the permission + model chips and
  // the token status strip, all read from live catalogues/projections.
  const composerBase = useComposerBase({ rpc: scheduleRpc, sessionId: selectedId })
  // The write promise is the actions' settle signal: returning it (not a
  // void fire-and-forget) is what makes the post-write projection read
  // start after session/selectModel has landed.
  const selectModelInSession = useCallback((provider: string, model: string, effort?: string) => {
    if (selectedId === undefined) return Promise.resolve()
    return selectSessionModel(scheduleRpc, selectedId, {
      provider,
      model,
      ...(effort === undefined ? {} : { reasoningEffort: effort }),
    })
      .catch((error: unknown) => {
        appStore.toast(error instanceof Error ? error.message : String(error))
      })
  }, [appStore, scheduleRpc, selectedId])
  // A settled chip write refreshes the session's projections: fr's cells
  // advance on the read path (the decision-51 fold discipline), so the
  // write's projection reaches this client through the checkpoint read, not
  // a push (the same face the SubagentLineage refresh rides). The local
  // chain serializes one read per write: `refreshSessionProjections`
  // coalesces concurrent calls onto the in-flight task, and a coalesced
  // read that started before the second write would answer without it —
  // the chain guarantees every write's read starts after the last one.
  const chipWriteRefreshChain = useRef<Promise<void>>(Promise.resolve())
  const refreshAfterChipWrite = useCallback(() => {
    if (selectedId === undefined) return
    chipWriteRefreshChain.current = chipWriteRefreshChain.current
      .then(() => refreshSessionProjections(scheduleRpc, selectedId, undefined, true).then(() => undefined))
      .catch(() => {})
  }, [scheduleRpc, selectedId])
  const composerBaseActions = useComposerBaseActions({
    executeCommandLine: (line) => executeCommandLine(line),
    selectModel: selectModelInSession,
    refreshAfterWrite: refreshAfterChipWrite,
  })
  useEffect(() => {
    if (modelSelection !== undefined) slash.applyProjection(selectedId, modelSelection)
  }, [modelSelection, selectedId, slash.applyProjection])
  // The intake hook owns the document drop listeners and the overlay state.
  // One predicate for both the drop listener and the overlay: dsh passes
  // `disabled={!canAcceptDrop}` to the overlay, so an invitation must never
  // appear while the listener would refuse the drop.
  const canAcceptDrop = selectedId !== undefined && !prompting && readOnlyReason === undefined
  const intakeState = useAttachmentIntake({
    canAcceptDrop,
    onAddFiles: (intake) => {
      // A directory drop is refused with its own line (the entry API is the
      // only source of that fact); every plain file enters normal intake.
      const plain = intake.files.filter((file) => !intake.directories.has(file))
      if (intake.directories.size > 0) appStore.toast(copyOf('attachment.directoryDesktopOnly'))
      if (plain.length > 0) addFiles(plain)
    },
    onPasteText: () => true,
    onPasteFiles: (intake) => {
      const plain = intake.files.filter((file) => !intake.directories.has(file))
      if (plain.length > 0) addFiles(plain)
    },
  })

  return {
    canAcceptDrop,
    composerBase,
    composerBaseActions,
    convScrollRef,
    feedback,
    feedbackController,
    followTailRef,
    followingTail,
    hasTurn,
    headerMode,
    headerParent,
    headerParentTitle,
    headerTitle,
    hero,
    intakeState,
    liveTitle,
    loadEarlier,
    loadEarlierSession,
    loadOlderTrajectory,
    loadQueueImage,
    messageActions,
    modelSelection,
    openFile,
    openPlan,
    openReview,
    phase,
    planProjection,
    plansByTurn,
    readOnlyReason,
    returnToBottom,
    selectModelInSession,
    selectedTimeline,
    sessionPreset,
    sessionPresetValue,
    sessionRunning,
    setFollowingTail,
    slash,
    statsFallback,
    submittedPlans,
    timelineView,
    titleProjection,
    turnDeliverables,
    turnFoot,
    turnProducedPaths,
  }
}
