/** Application shell (W1-e-3): assembles the web client over the W1-e-2
 * transport and binds the sample-geometry components to the app store.
 *
 * Lifecycle: one `createWebClient` per mounted App (StrictMode-safe via the
 * effect disposer); the mux carrier starts at assembly (a `$events` generation
 * can only become ready through the mux, so the carrier must run before the
 * ladder starts), and the recovery ladder starts on mount. The timeline effect
 * consumes `session.follow` for the selected session (snapshot fills, live
 * frames append, terminal renders — no generation reconnection). Waterfall
 * deliveries route to the approval/question cards; a card settles only after
 * its outcome is accepted by the transport (a failed delivery settles the
 * fail-closed `unavailable` presentation, never a fabricated success).
 */

import { useCallback, useEffect, useMemo, useRef, useState, type JSX } from 'react'
import {
  createInteractionApi,
  createWebClient,
  createWebConnectionRpc,
  ApiError,
  clientTimeZone,
  downloadSessionExport,
  saveExportBlob,
  sessionAddressOf,
  randomUuid,
  type GoalViewValue,
  type WebClient,
} from './api/index.ts'
import { RemoteStreamTerminalError } from './transport/index.ts'
import { appStore } from './state/app-store.ts'
import { ScheduleCatalog } from './components/ScheduleCatalog.tsx'
import { JobMenu } from './components/JobMenu.tsx'
import { PluginsMainPanel } from './components/plugins/PluginsMainPanel.tsx'
import { AutomationPanel } from './components/automation/AutomationPanel.tsx'
import { DOCUMENT_KIND, PLAN_KIND, RightDock } from './components/rightdock/RightDock.tsx'
import { readSidebarLayout } from './components/rightdock/persistence.ts'
import { changesReviewTab } from './components/deliverables/review-definition.ts'
import { PlanCards, submittedPlansOf, type SubmittedPlan } from './components/plan/PlanCards.tsx'
import {
  useComposerBase,
  useComposerBaseActions,
} from './components/composer-base/ComposerBase.tsx'
import { HeroShell, HeroWorkspaceRow } from './components/HeroShell.tsx'
import { selectSessionModel } from './api/model-directory.ts'
import { SessionStatsPills } from './components/stats/StatsPills.tsx'
import { ContextMeter } from './components/stats/ContextMeter.tsx'
import { deriveStats, type FoldRow } from './components/stats/stat-format.ts'
import { deriveTimeline } from './components/timeline.ts'
import { TrajectoryPane } from './components/trajectory/TrajectoryPane.tsx'
import { WelcomeNotice, welcomeAcknowledged } from './components/firstrun/WelcomeNotice.tsx'
import { GetStartedDialog, dismissGetStarted, getStartedDismissedPersisted } from './components/firstrun/GetStartedDialog.tsx'
import type { TimelineState } from './state/app-store.ts'
import type { SessionEventLike } from './api/stream.ts'
import { attachWaitRemainingMs } from './api/user-questions.ts'
import type { JobListFrame, JobFollowFrame, JobStreams } from './api/jobs.ts'
import type { TerminalFrame, TerminalStreams } from './api/terminal.ts'
import { projectionStores } from './state/projections.ts'
import { useAppState, useProjection } from './state/hooks.ts'
import { agentPresetRoster, agentPresetSelect } from './api/agent-presets.ts'
import { ChatFlow } from './components/ChatFlow.tsx'
import { useImageResolver } from './components/image-resolver.ts'
import { Composer } from './components/Composer.tsx'
import { exitPlanModeFace } from './components/plan/PlanChip.tsx'
import { GoalBar, goalActionsFor } from './components/goal/GoalBar.tsx'
import { ApprovalSeat } from './components/approval/ApprovalSeat.tsx'
import { QuestionSeat } from './components/questions/QuestionSeat.tsx'
import { Sidebar, type SidebarPanel } from './components/Sidebar.tsx'
import { useSidebarCollapse } from './components/use-sidebar-collapse.ts'
import { SessionHeader, type ConversationView } from './components/SessionHeader.tsx'
import {
  SubagentLineage,
  SubagentReadOnlyComposer,
  type ReadOnlyReason,
} from './components/SubagentLineage.tsx'
import { SettingsPage, type SettingsInvalidations } from './components/settings/SettingsPage.tsx'
import { useSettingsShell } from './components/settings/SettingsRoot.tsx'
import { TurnDeliverablesCards } from './components/DeliverablesCard.tsx'
import { turnDeliverablesOf } from './api/deliverables.ts'
import { FeedbackDialog, MessageFeedbackActions, useFeedbackSurface } from './components/FeedbackActions.tsx'
import { messageFeedbackControllers } from './api/feedback-controller.ts'
import { browserDraftHost, createDraftRegistry, type DraftRegistry } from './api/drafts.ts'
import {
  browserImageEncoder,
  submitDrafts,
  type ImageLimits,
} from './api/prompt-attachments.ts'
import { attachmentFailureText, copyOf } from './api/attachment-copy.ts'
import { callApi } from './api/rpc.ts'
import { updateSessionQueue, steerAll } from './api/queue.ts'
import { usePendingSubmissions, replacePendingSubmission, type PendingSubmission } from './state/submissions.ts'
import { QueueDock } from './components/queue/QueueDock.tsx'
import { TodoPanel, type TodoItem } from './components/TodoPanel.tsx'
import { subagentChatAddress } from './components/subagent-chat-address.ts'
import { SubagentSidebarChat } from './components/SubagentSidebarChat.tsx'
import { conversationT } from './components/conversation-locale.ts'
import { useChatPreferences } from './components/chat-preferences.ts'
import { useAttachmentIntake } from './components/attachment-intake.ts'
import { createFileUploadApi } from './api/upload.ts'
import { DropOverlay } from './components/AttachmentRail.tsx'
import { displayTitleOf } from './components/presentation.ts'
import { useSlashSurfaces } from './components/slash/use-slash.ts'
import { Toasts } from './components/Toasts.tsx'
import {
  forkSession as forkSessionCall,
  renameSession,
  sessionArchive,
  sessionPin,
  sessionUnarchive,
  sessionUnpin,
  copySessionId,
  writeClipboardText,
  SessionForkError,
} from './api/session-actions.ts'
import {
  useSessionRowMenu,
  useRenameRequest,
  useRowNotice,
  type RowMembership,
} from './api/session-row-menu.tsx'
import { SessionRenameDialog } from './components/session-actions/rows.tsx'
import type { RowActions } from './components/session-actions/rows.tsx'
import type { SessionSummaryRow } from './api/rpc.ts'
import type { WaterfallDelivery } from './transport/index.ts'
import { ShortcutShell, WebShortcuts, shortcutT } from './components/shortcuts/ShortcutShell.tsx'
import type { ShortcutCommand } from './components/shortcuts/types.ts'
import { useSyncExternalStore } from 'react'

/** The conversation header tab pair (the dsh `conversation.session.view`
 * tabs). `Trajectory` is the turn-aware ledger (dsh `ui-trajectory`, LEDGER
 * J3/K6); fr has no trajectory projection yet, so its pane renders the honest
 * empty state until that backend lands (Phase 6). The tabs sit in the header
 * only while a conversation is open — the Plugins/Automation main panels
 * replace the whole conversation face and show no tabs. */
const CENTER_VIEWS: readonly ConversationView[] = [
  { id: 'chat', label: '对话' },
  { id: 'trajectory', label: '轨迹' },
]

/** Whether one keydown is the New Session shortcut (A2, the dsh `session.new`
 * command: `KeyN` + primary). Fires only outside a text field so a modifier+N
 * typed into the composer still inserts text; alt/shift are excluded so the
 * chord stays the documented one. */
export function isNewSessionShortcut(
  event: Pick<KeyboardEvent, 'key' | 'metaKey' | 'ctrlKey' | 'altKey' | 'shiftKey' | 'target'>,
): boolean {
  if (event.key.toLowerCase() !== 'n') return false
  if (!(event.metaKey || event.ctrlKey) || event.altKey || event.shiftKey) return false
  const target = event.target as { isContentEditable?: unknown, tagName?: unknown } | null
  const typing = target !== null
    && typeof target === 'object'
    && (target.isContentEditable === true
      || target.tagName === 'INPUT'
      || target.tagName === 'TEXTAREA'
      || target.tagName === 'SELECT')
  return !typing
}

/** The goal bar slot (W3-c): renders the strip when the live goal snapshot
 * exists (the loading tri-state passes straight through — undefined renders
 * nothing per the dsh GoalBar). */
function GoalBarSlot(props: {
  sessionId: string | undefined
  goal: GoalViewValue | null | undefined
  activation: 'armed' | 'disarmed' | undefined
  onGoalRefreshed: (goal: GoalViewValue | null) => void
}): JSX.Element | null {
  const interactions = useMemo(() => createInteractionApi(createWebConnectionRpc()), [])
  const { sessionId, goal, onGoalRefreshed } = props
  if (sessionId === undefined || goal === null || goal === undefined) return null
  return (
    <GoalBar
      goal={goal}
      activation={props.activation}
      {...goalActionsFor(interactions, sessionId, goal, onGoalRefreshed)}
    />
  )
}

/** The Trajectory tab's honest empty pane (LEDGER J3/K6).
 *
 * dsh's Trajectory view is a turn-aware ledger with an inspector and virtual
 * list (`ui-trajectory`). fr has no trajectory projection yet — the data is a
 * Phase 6 (K6) deliverable. Rather than fabricate a ledger from the chat
 * events (a wrong model of a turn-aware ledger), this renders the empty state
 * dsh shows before any turn is recorded, so the tab is honest: the feature is
 * not yet backed, not silently blank. */

/** The composed application. */
export function App(): JSX.Element {
  const state = useAppState()
  const clientRef = useRef<WebClient | undefined>(undefined)
  const scheduleRpc = useMemo(() => createWebConnectionRpc(), [])
  const shortcuts = useMemo(() => new WebShortcuts(), [])
  const shortcutCatalog = useSyncExternalStore(shortcuts.catalog.subscribe, shortcuts.catalog.getSnapshot, shortcuts.catalog.getSnapshot)
  const newSessionShortcut = shortcutCatalog.find(row => row.id === 'session.new')
  // The W4-c stream faces ride the app mux (the typed adapters; the
  // mux client's open is the transport face both panels consume).
  const jobStreams = useMemo<JobStreams | undefined>(() => {
    const client = clientRef.current
    if (client === undefined) return undefined
    return {
      openJobStream: (endpoint, args, signal) =>
        client.mux.open(endpoint, { args }, signal) as AsyncIterable<JobListFrame | JobFollowFrame>,
    }
    // The client lands once at assembly; the mux face is stable.
  }, [])
  // The mux-backed terminal/job stream faces. `clientRef.current` is set in
  // the mount effect, so a `useMemo([])` here would capture `undefined`
  // forever (the terminal tab's create guard then silently no-ops). The faces
  // read the ref lazily at call time — the ref is stable, the client behind
  // it lands once at assembly.
  const terminalStreams = useMemo<TerminalStreams>(() => {
    return {
      openTerminalStream: (endpoint, args, signal, uplink) => {
        const client = clientRef.current
        if (client === undefined) throw new Error('连接尚未建立')
        return client.mux.open(endpoint, { args }, signal, uplink) as AsyncIterable<TerminalFrame>
      },
    }
  }, [])
  const [created, setCreated] = useState(false)
  const [busyError, setBusyError] = useState<string | undefined>(undefined)
  // The draft attachment registry (W6-a): one per mounted tree, rebuilt
  // when the connection caller changes (a new client means a new rpc face).
  const [drafts, setDrafts] = useState<readonly import('./api/drafts.ts').DraftAttachment[]>([])
  const registryRef = useRef<DraftRegistry | undefined>(undefined)
  // The registry instance in STATE, so the render path sees readiness. A ref
  // alone never re-renders, which would leave the add button and rail absent
  // until some unrelated state change.
  const [registry, setRegistry] = useState<DraftRegistry | undefined>(undefined)
  // The center-column panel (the dsh sidebar top list): the conversation is
  // the default face; Plugins and Automation tasks open as whole main panels
  // that replace it. Settings is a modal overlay (not a panel), so it lives in
  // `settingsShell` below.
  const [panel, setPanel] = useState<SidebarPanel>('chat')
  // The sidebar collapse rail (A10): the hook owns the collapsed target and
  // the frame's discrete animation window (kept out of the mount effect's way).
  const sidebarCollapse = useSidebarCollapse()
  const { dockOpen, setDockOpen } = sidebarCollapse
  // The conversation header tab (Chat / Trajectory; only meaningful while the
  // conversation panel is the active face).
  const [conversationTabState, setConversationTabState] = useState('chat')
  const codingPreferences = useChatPreferences()
  const conversationTab = codingPreferences.codingView ? conversationTabState : 'chat'
  const setConversationTab = setConversationTabState
  // A one-shot trajectory focus request from a tool card's inspect action (the
  // dsh `openView('trajectory', callId)`).
  const [trajectoryFocus, setTrajectoryFocus] = useState<string | null>(null)
  const onInspectCall = useCallback((callId: string) => {
    setTrajectoryFocus(callId)
    setConversationTab('trajectory')
  }, [])
  // Sessions whose dock was opened, in open order: each keeps its RightDock
  // mounted (hidden) across session switches — the dsh off-screen retention.
  const [dockSessions, setDockSessions] = useState<readonly string[]>([])
  const [activeDockSessionId, setActiveDockSessionId] = useState<string | undefined>(undefined)
  // Opening the dock enrolls the session in the off-screen retention list;
  // closing the dock removes it (its surface and terminals end with it).
  const openDock = (): void => {
    if (selectedId === undefined) {
      // The dock is a per-session surface (the dsh Session views): with no
      // session selected there is nothing to host, so say so instead of
      // flipping the corner silently.
      appStore.toast('请先选择一个会话')
      return
    }
    setDockSessions((sessions) => sessions.includes(selectedId) ? sessions : [...sessions, selectedId])
    setActiveDockSessionId(selectedId)
    setDockOpen(true)
  }
  const activateDockSession = (sessionId: string): void => {
    setDockSessions(sessions => sessions.includes(sessionId) ? sessions : [...sessions, sessionId])
    setActiveDockSessionId(sessionId)
    setDockOpen(true)
  }
  const closeDock = (): void => {
    setDockOpen(false)
    setActiveDockSessionId(undefined)
  }
  // A tab a caller asks the right dock to claim (the plan card / review opener);
  // the dock consumes it on mount.
  const [pendingDockTab, setPendingDockTab] = useState<{ kind: string; contentId: string; title: string; initialIndex?: number } | undefined>(undefined)
  // A review-only plan document (a plan-review request without a logged call);
  // the dock's `plan:review` tab renders it.
  const [temporaryPlan, setTemporaryPlan] = useState<{ title: string; markdown: string } | undefined>(undefined)
  // The settings panel's own shell state (open flag, active section) and the
  // invalidation face its describe mirror subscribes to (W6-d).
  const settingsShell = useSettingsShell('appearance')
  // First-run surfaces (L1/L2): the versioned Preview Notice shows once until
  // acknowledged; the Get started dialog shows once when no model provider is
  // configured (fr keeps everything local, so it offers Add API Key → settings).
  // Its dismissal persists (the dsh onboarding state): a reader who closed the
  // dialog once has seen it; only a provider-less config with no dismissal on
  // record opens it again.
  const [welcomeOpen, setWelcomeOpen] = useState(() => !welcomeAcknowledged())
  const [getStartedDismissed, setGetStartedDismissed] = useState(() => getStartedDismissedPersisted())
  const settingsInvalidations = useMemo<SettingsInvalidations | undefined>(() => {
    if (clientRef.current === undefined) return undefined
    return {
      subscribe: (event, listener) => {
        const client = clientRef.current
        if (client === undefined) return () => {}
        return client.events.subscribe(event, listener)
      },
    }
    // The client lands once at assembly; the event face is stable.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [created])
  const [prompting, setPrompting] = useState(false)
  const promptingRef = useRef(0)
  // The draft image preview (the sample's zoom-in thumbnail; W6-a).
  const [previewImage, setPreviewImage] = useState<string | undefined>(undefined)

  // One client per mounted tree; the disposer stops the ladder and drops
  // every registration (StrictMode's mount/unmount/mount exercises this).
  // Answerer replacement settles pending deliveries through the transport's
  // stale-delivery path; the store cards they left unsettled are failed
  // closed here so no ghost card outlives its delivery.
  useEffect(() => {
    const rpc = createWebConnectionRpc()
    const client = createWebClient(rpc, {
      onStateChange: (connection) => { appStore.setConnection(connection) },
      onConnected: () => { appStore.advanceConnectionGeneration() },
    }, {}, {
      onSessionListEmit: () => { void refreshSessions() },
    })
    // The mux carrier must run before any generation can open (the `$events`
    // stream itself rides the mux): start once here, reconnect per attempt
    // through the ladder's sinks.
    client.mux.start()
    clientRef.current = client
    const closeOnPageHide = (): void => { client.dispose() }
    window.addEventListener('pagehide', closeOnPageHide)
    setCreated(true)
    return () => {
      window.removeEventListener('pagehide', closeOnPageHide)
      setCreated(false)
      clientRef.current = undefined
      client.dispose()
      appStore.failOpenWaterfalls()
      // Drop every per-session feedback controller: each holds subscribers and
      // an operation tail, and a session's controller must not outlive the
      // surface that owns it (a stale one would also bind the dead rpc face).
      messageFeedbackControllers.disposeAll()
    }
  }, [])

  // Start the ladder once the client exists (not inside the mount effect:
  // the start must survive StrictMode's double-invoke of this second effect).
  useEffect(() => {
    if (!created) return
    clientRef.current?.controller.start()
    void refreshSessions()
  }, [created])

  const selectedId = state.sessions.selectedId
  useEffect(() => {
    if (selectedId === undefined || readSidebarLayout(selectedId) === undefined) return
    openDock()
  }, [selectedId])
  const connected = state.connection.state === 'connected'
  const imageResolver = useImageResolver(scheduleRpc, selectedId)
  const running = state.sessions.rows.find((row) => row.sessionId === selectedId)?.running === true
  const selectedRow = state.sessions.rows.find((row) => row.sessionId === selectedId)
  const subagentIdentity = useProjection(selectedRow?.origin === 'subagent' ? selectedId : undefined, 'subagent')
  const queueMutable = selectedRow?.origin !== 'subagent'
    || (typeof subagentIdentity === 'object' && subagentIdentity !== null
      && Reflect.get(subagentIdentity, 'mode') === 'continuable')
  const inboxProjection = useProjection(selectedId, 'inbox')
  const todosProjection = useProjection(selectedId, 'todos') as readonly TodoItem[] | null | undefined
  const pendingSubmissions = usePendingSubmissions(selectedId)
  useEffect(() => {
    setDrafts(registryRef.current?.drafts(selectedId ?? '') ?? [])
  }, [selectedId])

  // The preset roster for the staged new-session seat (9g): one read on
  // connect; a refusal leaves the seat absent (capability honesty — the
  // plain new-session button keeps composing the backend default). It sits
  // after the ladder's own effect on purpose: the assembly contract pins
  // the first mount effect as the mux-carrier start.
  const [presetOptions, setPresetOptions] = useState<readonly { readonly id: string, readonly name?: string, readonly description?: string, readonly isDefault?: boolean }[] | undefined>(undefined)
  useEffect(() => {
    if (!created) return
    let cancelled = false
    void agentPresetRoster(scheduleRpc)
      .then((roster) => {
        if (cancelled) return
        // Broken rows are not selectable compositions (the dsh
        // presetOptions filter); the roster's isDefault rides through so the
        // hero seat parks on the preset New Session will actually compose.
        setPresetOptions(
          roster.presets
            .filter((preset) => preset.broken === undefined)
            .map((preset) => ({
              id: preset.id,
              name: preset.name,
              description: preset.description,
              isDefault: preset.isDefault,
            })),
        )
      })
      .catch(() => {
        if (!cancelled) setPresetOptions(undefined)
      })
    return () => { cancelled = true }
  }, [created, scheduleRpc])

  // The timeline consumption loop: one follow stream per selected session,
  // snapshot first, live frames appended, terminal recorded (never
  // reconnected). A carrier-class failure before the first frame (the ladder
  // still handshaking) leaves the timeline non-terminal: the loop re-runs
  // once the connection lands. The snapshot's `projections` block seeds the
  // session's projection store as cached rows (the dsh follow-opening
  // baseline; a later control stream or frame outranks it).
  useEffect(() => {
    const client = clientRef.current
    if (!created || client === undefined || selectedId === undefined) return
    if (!connected) return
    const controller = new AbortController()
    const sessionId = selectedId
    // A subagent child with a retained dock streams from RightDock, its only
    // long-lived owner; the selected view reads the same app-store timeline.
    const selectedRow = state.sessions.rows.find((row) => row.sessionId === sessionId)
    if (selectedRow?.origin === 'subagent' && dockSessions.includes(sessionId)) return
    const address = selectedRow === undefined
      ? { kind: 'session' as const, sessionId }
      : sessionAddressOf(selectedRow)
    void (async () => {
      try {
        for await (const frame of client.streams.follow({
          address,
          assistantStream: true,
        }, controller.signal)) {
          if (frame.type === 'snapshot') {
            const current = appStore.timeline(sessionId)
            appStore.setTimeline(sessionId, {
              ...current,
              events: frame.records.map(record => record.event),
              cursor: frame.cursor,
              hasMore: frame.hasMore,
            })
            projectionStores.store(sessionId).applyCached(frame.projections.values)
          } else if (frame.type === 'event') {
            appStore.appendEvent(sessionId, frame.event)
          } else {
            appStore.appendAssistant(sessionId, frame.frame)
          }
        }
        appStore.setTimelineTerminal(sessionId)
      } catch (error) {
        if (controller.signal.aborted) return
        if (error instanceof RemoteStreamTerminalError) {
          appStore.setTimelineTerminal(sessionId, `${error.code}: ${error.message}`)
          return
        }
        // A carrier-class failure (not yet connected, socket lost mid-start)
        // is retryable: leave the timeline open and let the next connection
        // state flip re-run this loop.
      }
    })()
    return () => { controller.abort() }
  }, [created, selectedId, connected, dockSessions])

  // The control stream: opened per connection so projection replacement
  // frames keep flowing. The baseline seeds each session's projection store
  // as cached rows; a replacement frame applies as sequenced (higher seq
  // wins, cached yields — the dsh ProjectionValueStore semantics). A poison
  // frame records the terminal toast instead of killing the stream silently.
  useEffect(() => {
    const client = clientRef.current
    if (!created || client === undefined || !connected) return
    const controller = new AbortController()
    void (async () => {
      try {
        for await (const frame of client.streams.control(controller.signal)) {
          if (frame.type === 'baseline') {
            for (const [sessionId, block] of Object.entries(frame.value.projections)) {
              projectionStores.store(sessionId).applyCached(block.values)
            }
          } else {
            projectionStores.store(frame.sessionId).apply(frame.key, frame.value, frame.seq)
          }
        }
      } catch (error) {
        if (!controller.signal.aborted) {
          const reason = error instanceof Error ? error.message : String(error)
          appStore.toast(`control stream: ${reason}`)
        }
      }
    })()
    return () => { controller.abort() }
  }, [created, connected])

  const refreshSessions = useCallback(async () => {
    const client = clientRef.current
    if (client === undefined) return
    try {
      const value = await client.sessions.list()
      appStore.setSessionRows(value.items)
      appStore.setSessionError(undefined)
    } catch (error) {
      const reason = error instanceof ApiError ? `${error.code}: ${error.message}` : String(error)
      appStore.setSessionError(reason)
    }
  }, [])

  const selectSession = useCallback(async (sessionId: string) => {
    appStore.selectSession(sessionId)
  }, [])

  // The hero preset seat (D64): the staged composition the next New Session
  // (or the composer send over no session) rides. Picking clears when a
  // session composes with it (newSession consumed the staged value).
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

  // ---- session row actions (W6-c) -------------------------------------
  // Every row verb raises through the row-notice hook so a refused or failed
  // action surfaces instead of reading as a dead control; the notice renders
  // through the app's toast surface (the dsh keyed row toast, reduced to the
  // one notice line the toast carries).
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

  // The draft registry: one per mounted tree (the StrictMode-safe
  // disposer aborts every in-flight upload). A new client tears the old
  // registry down so no upload outlives its rpc face.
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

  // The deployment's real admission ceilings (W6-a). Read once per client
  // and kept: absent means "no local gate" — the backend still fail-closes,
  // and guessing a ceiling would refuse files the host would accept.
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

  // The goal activation face (W3-c): the goals.get live read seeds the
  // badge (armed/disarmed); the `goal/activation-changed` notification
  // refreshes it in place.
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

  // The waterfall cards: one delivery handler routes approval/question by
  // event name; a delivery whose signal aborts settles its card unavailable.
  useEffect(() => {
    const client = clientRef.current
    if (!created || client === undefined) return
    client.setWaterfallCards((delivery: WaterfallDelivery) => {
      if (delivery.event === 'approval/request') {
        appStore.putApproval({
          eventId: delivery.eventId,
          request: delivery.request,
          settled: undefined,
          reply: (outcome) => { delivery.reply(outcome) },
        })
        const onAbort = () => {
          appStore.settleApproval(delivery.eventId, 'unavailable')
        }
        if (delivery.signal.aborted) onAbort()
        else delivery.signal.addEventListener('abort', onAbort, { once: true })
        return
      }
      if (delivery.event === 'user-questions/request') {
        appStore.putQuestion({
          eventId: delivery.eventId,
          request: delivery.request,
          settled: undefined,
          reply: (outcome) => { delivery.reply(outcome) },
        })
        const onAbort = () => {
          appStore.settleQuestion(delivery.eventId, 'unavailable')
        }
        if (delivery.signal.aborted) onAbort()
        else delivery.signal.addEventListener('abort', onAbort, { once: true })
      }
    })
    return () => { client.setWaterfallCards(undefined) }
  }, [created])

  // The answer path: the card shows a settling presentation and settles to
  // its terminal word only when the transport accepted the outcome. A
  // rejection settles fail-closed (`unavailable`) — never a fabricated
  // success (the delivery task's failure fails the whole generation, and the
  // backend ask fail-closes to 'unavailable' with it).
  const answerApproval = useCallback(async (eventId: string, decision: 'allowed-once' | 'rejected'): Promise<void> => {
    const card = appStore.getSnapshot().approvals.find((row) => row.eventId === eventId)
    if (card?.reply === undefined) throw new Error('approval has no delivery to answer')
    try {
      card.reply({ kind: 'result', value: { answer: decision } })
      appStore.settleApproval(eventId, decision)
    } catch (error) {
      appStore.settleApproval(eventId, 'unavailable')
      appStore.toast('approval: the answer could not be delivered')
      throw error
    }
  }, [])

  const answerQuestion = useCallback(async (eventId: string, answers: readonly { id: string, selected: string[], custom?: string }[]): Promise<void> => {
    const card = appStore.getSnapshot().questions.find((row) => row.eventId === eventId)
    if (card?.reply === undefined) throw new Error('question has no delivery to answer')
    try {
      card.reply({ kind: 'result', value: { answers } })
      appStore.settleQuestion(eventId, 'answered')
    } catch (error) {
      appStore.settleQuestion(eventId, 'unavailable')
      appStore.toast('question: the answer could not be delivered')
      throw error
    }
  }, [])

  // The question card's foreground-wait face (dsh `attachWait`): resolve this
  // request's call from the `userQuestions` projection (active row whose
  // questions match) and open its wait for the remaining deadline.
  const questionProjection = useProjection(selectedId, 'userQuestions')
  const resolveQuestionCallId = useCallback((questions: readonly { id: string; question: string }[]): string | undefined => {
    if (typeof questionProjection !== 'object' || questionProjection === null) return undefined
    const active = (questionProjection as { active?: unknown }).active
    if (!Array.isArray(active)) return undefined
    const signature = questions.map((item) => item.id).join('\u0000')
    for (const row of active) {
      if (typeof row !== 'object' || row === null) continue
      const candidate = row as { callId?: unknown; questions?: unknown }
      if (typeof candidate.callId !== 'string' || !Array.isArray(candidate.questions)) continue
      const ids = candidate.questions.map((q) => (typeof q === 'object' && q !== null ? String((q as { id?: unknown }).id ?? '') : '')).join('\u0000')
      if (ids === signature) return candidate.callId
    }
    return undefined
  }, [questionProjection])
  const attachQuestionWait = useCallback(async (callId: string): Promise<number | undefined> => {
    const client = clientRef.current
    if (client === undefined || selectedId === undefined) return undefined
    const controller = new AbortController()
    try {
      return await attachWaitRemainingMs(client.mux, selectedId, callId, controller.signal)
    } finally {
      controller.abort()
    }
  }, [selectedId])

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

  const selectedTimeline = state.timelines[selectedId ?? ''] ?? {
    events: [],
    cursor: 0,
    hasMore: false,
    assistant: [],
    terminal: undefined,
  }
  // The conversation phase (dsh `conversationPhase`, snapshot.ts): a session
  // is `blank` until its first `turn/start`. fr's session summary lists
  // config records (agent-preset/permission/sandbox/approval) that are NOT
  // turns, so the old `events.length === 0` test never held for a fresh
  // session and the hero group was skipped (D41). The hero renders while the
  // selected session has no turn and nothing is running; a trajectory tab
  // keeps its own view. The `blank` listSummary field is not consumed: fr's
  // `session.list` hardcodes it (crates/fr-web-api session.rs), so the real
  // evidence is the projection's `turn/start`.
  const hasTurn = panel === 'chat'
    && conversationTab === 'chat'
    && selectedTimeline.events.some((event) => event.type === 'turn/start')
  const sessionRunning = state.sessions.rows.find((row) => row.sessionId === selectedId)?.running === true
  // The hero renders for any blank conversation — selected or not (dsh shows
  // it on a bare landing too) — while it has no turn and nothing is running.
  const phase: 'hero' | 'active' = !hasTurn && !sessionRunning && selectedTimeline.assistant.length === 0
    ? 'hero'
    : 'active'
  const hero = phase === 'hero'
  // The turn-tail branch action (W6-c): fork at the turn/end seq, then open
  // the child. Failure leaves the source view unchanged and silent (the dsh
  // `apply.ts` branch comment: "Fork or child-title failure leaves the source
  // view unchanged.").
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

  // The turn-footer deliverable seat (W5-e-3): the timeline's presented and
  // changed-files events grouped by turn, so each turn's tail renders that
  // turn's deliveries under its answer. The branch action and usage pill are
  // owned by the ChatFlow turn-tail row; this seat carries only the domain
  // cards the timeline node set does not.
  const turnDeliverables = useMemo(
    () => new Map(turnDeliverablesOf(selectedTimeline.events).map((row) => [row.turn, row])),
    [selectedTimeline.events],
  )
  // The per-turn produced file paths (the inline-code mention vocabulary; the
  // closing turn's deliverables). Absent paths leave an inline-code token inert.
  const turnProducedPaths = useMemo(
    () => new Map([...turnDeliverables].map(([turn, row]) => [turn, row.presented.map((file) => file.path)])),
    [turnDeliverables],
  )
  // Open one produced file in the right dock (the dsh `chatFileMentions` opener:
  // a `file:<path>` document tab).
  const openFile = useCallback((path: string) => {
    if (selectedId !== undefined) activateDockSession(selectedId)
    setPendingDockTab({ kind: DOCUMENT_KIND, contentId: `file:${path}`, title: path.split('/').at(-1) ?? path })
  }, [selectedId])
  // The turn-footer plan seat (K4): submitted `exit_plan_mode` plans grouped by
  // turn, each rendered as a card that opens its plan in the right dock.
  const submittedPlans = useMemo(() => submittedPlansOf(selectedTimeline.events), [selectedTimeline.events])
  // The stats-pill fallback: the window-scoped fold (the dsh `deriveStats`)
  // used only while the `sessionStats` projection is unserved.
  const statsFallback = useMemo(() => deriveStats(timelineFoldRows(selectedTimeline)), [selectedTimeline])
  // The trajectory's older-page loader: one `session/page` walk back using the
  // snapshot cursor, prepending the records the live log does not already hold.
  const loadOlderTrajectory = useCallback(async (): Promise<boolean> => {
    if (selectedId === undefined || !selectedTimeline.hasMore) return false
    const row = state.sessions.rows.find((candidate) => candidate.sessionId === selectedId)
    const address = row === undefined ? { kind: 'session' as const, sessionId: selectedId } : sessionAddressOf(row)
    const firstSeq = selectedTimeline.events[0]?.seq
    try {
      const page = await callApi<{ records: readonly { event: SessionEventLike }[]; hasMore: boolean }>(
        createWebConnectionRpc(),
        'session/page',
        { address, throughSeq: selectedTimeline.cursor, ...(firstSeq === undefined ? {} : { beforeSeq: firstSeq }) },
      )
      if (selectedId === undefined) return false
      const events = page.records.map((record) => record.event)
      appStore.prependEarlier(selectedId, events, page.hasMore)
      return events.length > 0
    } catch (error) {
      const reason = error instanceof ApiError ? `${error.code}: ${error.message}` : String(error)
      appStore.toast(`更早的历史加载失败：${reason}`)
      return false
    }
  }, [selectedId, selectedTimeline.hasMore, selectedTimeline.cursor, selectedTimeline.events, state.sessions.rows])
  const plansByTurn = useMemo(() => {
    const groups = new Map<number, SubmittedPlan[]>()
    for (const plan of submittedPlans) {
      const list = groups.get(plan.turn) ?? []
      list.push(plan)
      groups.set(plan.turn, list)
    }
    return groups
  }, [submittedPlans])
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
  // The message-feedback surface (W5-e-3): one controller per session binds
  // every assistant message's rating controls, and the surface owns the one
  // dialog. The rpc face is the same connection caller the other slices use.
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
  }), [feedbackController, feedback.openDialog])
  // The live folded title (the `title` projection's view half, a string). It
  // outranks the list row's snapshot so an auto-titled session (the title
  // service folds `session/title` after the first turn) updates the header and
  // the row without a re-list; a session that has folded no title yet yields
  // to the row's chain (which itself falls back to cwd, then id).
  const titleProjection = useProjection(selectedId, 'title')
  const liveTitle = typeof titleProjection === 'string' ? titleProjection : undefined
  // The header lineage (W5-e-0b): the display-title chain over the selected
  // row; a subagent child resolves its parent's title from the same list.
  const headerTitle = selectedRow === undefined || selectedId === undefined
    ? '新会话'
    : displayTitleOf(liveTitle ?? selectedRow.title, selectedRow.cwd, selectedId)
  const headerParent = selectedRow?.parentSessionId === undefined
    ? undefined
    : state.sessions.rows.find((row) => row.sessionId === selectedRow.parentSessionId)
  const headerParentTitle = headerParent === undefined
    ? undefined
    : displayTitleOf(headerParent.title, headerParent.cwd, headerParent.sessionId)
  // The composer owner for an addressed child (the dsh `selectReadOnlySubagent`):
  // a one-shot child is history only, an unknown-mode child must be read
  // before its continuation is known, and an offline parent owns nothing —
  // all three replace the normal composer. A running parent-offline child
  // keeps the default composer so its Stop stays reachable.
  const readOnlyReason: ReadOnlyReason | undefined = readOnlyReasonOf(
    selectedRow,
    useProjection(selectedRow?.origin === 'subagent' ? selectedId : undefined, 'subagent'),
  )
  const loadQueueImage = useCallback(async (attachment: import('./components/AssistantMarkdown.tsx').ImageAttachment) => {
    const deadline = Date.now() + 30_000
    while (Date.now() < deadline) {
      const url = imageResolver.loadImage(attachment)
      if (url !== undefined) return url
      await new Promise((resolve) => { setTimeout(resolve, 50) })
    }
    throw new Error('排队图片读取失败')
  }, [imageResolver])
  // The slash surfaces (W6-b): the trigger menu over the cached command
  // catalogue plus the `@` reference source, and the `/model` popupSelect.
  const composerInputRef = useRef<HTMLDivElement | null>(null)
  // The chat scroll transcript (dsh ChatView `scroll.followingTail`): the
  // "back to bottom" control renders only while the reader is scrolled away
  // from the tail, and the transcript auto-follows the tail while following.
  // `followingTail` mirrors dsh `ScrollFollow.nearBottom` with the reading
  // threshold 25px (FOLLOW_THRESHOLD 24 + 1). The scroll box's own border box
  // never changes as the transcript grows, so a MutationObserver on its subtree
  // drives growth; a scroll listener settles reader moves and the
  // programmatic pin.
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
  const slash = useSlashSurfaces({
    created,
    inputRef: composerInputRef,
    readOnly: readOnlyReason !== undefined,
    executeCommandLine,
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
  const selectModelInSession = useCallback((provider: string, model: string) => {
    if (selectedId === undefined) return
    void selectSessionModel(scheduleRpc, selectedId, { provider, model })
      .catch((error: unknown) => {
        appStore.toast(error instanceof Error ? error.message : String(error))
      })
  }, [scheduleRpc, selectedId])
  const composerBaseActions = useComposerBaseActions({
    executeCommandLine: (line) => { void executeCommandLine(line) },
    selectModel: selectModelInSession,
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
  return (
    <div
      className="frame"
      id="frame"
      ref={sidebarCollapse.frameRef}
      data-animating={sidebarCollapse.animating ? '' : undefined}
      style={{ gridTemplateColumns: dockOpen && panel === 'chat'
        ? `${sidebarCollapse.collapsed ? '56px' : '280px'} minmax(400px, 1fr) minmax(0px, 0.45fr)`
        : `${sidebarCollapse.collapsed ? '56px' : '280px'} minmax(0px, 1fr) 0px` }}
      data-rightbar-collapsed={!(dockOpen && panel === 'chat') || undefined}
    >
      <Sidebar
        newSessionShortcut={newSessionShortcut}
        collapsed={sidebarCollapse.collapsed}
        onToggleCollapsed={sidebarCollapse.toggle}
        rows={state.sessions.rows}
        selectedId={selectedId}
        error={state.sessions.error}
        onSelect={(sessionId) => { void selectSession(sessionId); setPanel('chat') }}
        onNewSession={() => { void newSession() }}
        onSearch={undefined}
        panel={panel}
        onPanel={setPanel}
        onOpenSettings={() => { settingsShell.openPanel('appearance') }}
        onOpenFeedback={() => { appStore.toast('反馈：请通过 composer 的 /feedback 对具体回复评分') }}
        rowActions={rowActions}
        rowMenu={(row, membership) => rowMenu(row, membership)}
      />
      <div className="centerCol">
        {panel === 'plugins'
          ? (
              <div className="mainPanel" data-panel-face="plugins">
                <PluginsMainPanel
                  rpc={created ? scheduleRpc : undefined}
                  invalidations={settingsInvalidations}
                />
              </div>
            )
          : panel === 'automation'
            ? (
                <div className="mainPanel" data-panel-face="automation">
                  <AutomationPanel
                    rpc={scheduleRpc}
                    events={created && clientRef.current !== undefined
                      ? {
                          subscribeChanged: (listener) => {
                            const client = clientRef.current
                            if (client === undefined) return () => {}
                            return client.events.subscribe('schedule/changed', listener)
                          },
                        }
                      : undefined}
                    onNewTask={() => { setPanel('chat'); void newSession() }}
                  />
                </div>
              )
            : (
                <div className="convRoot" id="convRoot" data-phase={phase}>
                  <SessionHeader
                    title={headerTitle}
                    parentTitle={headerParentTitle}
                    subagent={selectedRow?.origin === 'subagent'}
                    agentPreset={sessionPreset}
                    lineage={selectedId === undefined
                      ? undefined
                      : (
                          <SubagentLineage
                            sessionId={selectedId}
                            displayTitle={headerTitle}
                            parentSessionId={selectedRow?.parentSessionId}
                            rows={state.sessions.rows}
                            rpc={scheduleRpc}
                            onOpenChild={(childSessionId) => {
                              void selectSession(childSessionId)
                              setPanel('chat')
                            }}
                            onActivate={(parentSessionId, childSessionId) => {
                              activateDockSession(parentSessionId)
                              setPendingDockTab({ kind: 'subagentchat', contentId: subagentChatAddress(parentSessionId, childSessionId), title: '聊天' })
                            }}
                          />
                        )}
                    views={preferences.codingView ? CENTER_VIEWS : CENTER_VIEWS.filter(view => view.id === 'chat')}
                    view={conversationTab}
                    onView={setConversationTab}
                    modeLabel={headerMode}
                    utilities={(
                      <>
                        <JobMenu
                          rpc={scheduleRpc}
                          streams={jobStreams}
                          sessionId={selectedId}
                        />
                        <ScheduleCatalog
                          rpc={scheduleRpc}
                          events={created && clientRef.current !== undefined
                            ? {
                                subscribeChanged: (listener) => {
                                  const client = clientRef.current
                                  if (client === undefined) return () => {}
                                  return client.events.subscribe('schedule/changed', listener)
                                },
                              }
                            : undefined}
                        />
                      </>
                    )}
                    corner={(
                      <button
                        type="button"
                        className={dockOpen ? 'headerCornerBtn headerCornerBtnActive' : 'headerCornerBtn'}
                        aria-label={dockOpen ? '收起右侧栏' : '打开右侧栏'}
                        aria-pressed={dockOpen}
                        title={dockOpen ? '收起右侧栏' : '打开右侧栏'}
                        onClick={() => { if (dockOpen) closeDock(); else openDock() }}
                      >
                        <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden="true"><rect x="1.5" y="2.5" width="13" height="11" rx="2" /><path d="M10 2.5v11" /></svg>
                      </button>
                    )}
                  />
                  <div className="body">
                    <div className="scrollBody" data-conversation-scroll="" id="convScroll" ref={convScrollRef}>
                      {panel === 'chat' && conversationTab === 'trajectory'
                        ? <TrajectoryPane events={selectedTimeline.events} frames={selectedTimeline.assistant} hasMore={selectedTimeline.hasMore} imageResolver={imageResolver} loadOlder={loadOlderTrajectory} viewRequest={trajectoryFocus === null ? null : { view: 'trajectory', focus: trajectoryFocus }} onViewRequestConsumed={() => { setTrajectoryFocus(null) }} />
                        : null}
                      {hero
                        ? (
                            <div className="composerStack composerHero">
                              <HeroShell />
                              <HeroWorkspaceRow cwd={selectedRow?.cwd} modeLabel={headerMode} presetOptions={visiblePresetOptions} stagedPreset={stagedPreset} onPickPreset={pickStagedPreset} />
                            </div>
                          )
                        : null}
                      {!hero && panel === 'chat' && conversationTab === 'chat'
                        ? (
                            <div className="viewArea chatFrame" id="viewChat">
                              <ChatFlow
                                sessionId={selectedId}
                                timeline={selectedTimeline}
                                cwd={selectedRow?.cwd}
                                onBranch={branchAt}
                                actions={messageActions}
                                loadImage={imageResolver.loadImage}
                                turnFoot={turnFoot}
                                onInspectCall={preferences.codingView ? onInspectCall : undefined}
                                onOpenFile={openFile}
                                turnProducedPaths={turnProducedPaths}
                              />
                              {!followingTail
                                ? (
                                    <div className="toBottomSlot" id="toBottomSlot">
                                      <button type="button" className="toBottom" aria-label="回到底部" id="toBottomBtn" onClick={returnToBottom}>
                                        <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true"><path d="m3.5 6 4.5 4.5L12.5 6" strokeLinecap="round" strokeLinejoin="round" /></svg>
                                      </button>
                                    </div>
                                  )
                                : null}
                            </div>
                          )
                        : null}
                      <div className="composerSeat" data-composer-seat="" data-conversation-region="composer">
                        <ApprovalSeat
                          cards={state.approvals}
                          onAnswer={answerApproval}
                          events={selectedTimeline.events}
                        />
                        <QuestionSeat
                          cards={state.questions}
                          onAnswer={answerQuestion}
                          openPlan={openPlan}
                          resolveCallId={resolveQuestionCallId}
                          attachWait={attachQuestionWait}
                          openTemporaryPlan={(document) => {
                            setTemporaryPlan(document)
                            if (selectedId !== undefined) {
                              setDockSessions((sessions) => sessions.includes(selectedId) ? sessions : [...sessions, selectedId])
                            }
                            setDockOpen(true)
                            setPendingDockTab({ kind: PLAN_KIND, contentId: 'plan:review', title: document.title })
                          }}
                        />
                        {selectedId !== undefined && (
                          <QueueDock
                            inbox={inboxProjection as import('./components/queue/QueueDock.tsx').InboxState | undefined}
                            running={running}
                            queueMutable={queueMutable}
                            pending={pendingSubmissions}
                            updateQueue={async (itemId, action) => {
                              await updateSessionQueue(scheduleRpc, selectedId, itemId, action)
                            }}
                            notify={(_level, text) => { appStore.toast(text) }}
                            loadImage={loadQueueImage}
                          />
                        )}
                        {selectedId !== undefined
                          ? <TodoPanel todos={todosProjection ?? []} t={conversationT} />
                          : null}
                        <GoalBarSlot
                          sessionId={selectedId}
                          goal={goalLive.goal}
                          activation={goalLive.activation}
                          onGoalRefreshed={(goal) => { setGoalLive({ goal, activation: goal?.activation }) }}
                        />
                        {readOnlyReason !== undefined
                          ? <SubagentReadOnlyComposer reason={readOnlyReason} />
                          : (
                              <Composer
                                hero={hero}
                                sessionId={selectedId}
                                connection={state.connection.state}
                                busyError={busyError}
                                prompting={prompting}
                                running={running}
                                plan={planProjection}
                                onExitPlanMode={exitPlanModeFaceFactory(selectedId)}
                                onPrompt={(text) => submitPrompt(text)}
                                onCancel={() => { void cancelRun() }}
                                attachments={attachmentSeat}
                                inputRef={composerInputRef}
                                menu={slash.menuSession === undefined || slash.menuSnapshot === undefined
                                  ? undefined
                                  : {
                                      session: slash.menuSession,
                                      snapshot: slash.menuSnapshot,
                                      onRefused: (message) => { appStore.toast(message) },
                                      bindReplaceSpan: (replace) => { slash.replaceDraftSpanRef.current = replace },
                                      bindPickFiles: (pick) => { slash.pickFilesRef.current = pick },
                                    }}
                                popup={slash.popupState === undefined || slash.popupController === undefined
                                  ? undefined
                                  : { controller: slash.popupController, state: slash.popupState }}
                                base={{
                                  permissionLabel: composerBase.permissionLabelText,
                                  permissionOptions: composerBase.permissionOptions,
                                  modelLabel: composerBase.modelLabelText,
                                  modelOptions: composerBase.modelOptions,
                                  onPickPermission: composerBaseActions.onPickPermission,
                                  onPickModel: composerBaseActions.onPickModel,
                                }}
                              />
                            )}
                        <div className="composerStats" role="status" aria-label="会话状态">
                          <SessionStatsPills
                            sessionStats={composerBase.sessionStats}
                            tokenUsage={composerBase.tokenUsage}
                            fallbackStats={statsFallback}
                            mode="standard"
                          />
                          <ContextMeter pressure={composerBase.contextPressure} breakdown={composerBase.contextBreakdown} />
                        </div>
                      </div>
                    </div>
                  </div>
                </div>
              )}
        <WelcomeNotice open={welcomeOpen} onContinue={() => { setWelcomeOpen(false) }} />
        <GetStartedDialog
          open={!welcomeOpen && !getStartedDismissed && composerBase.modelOptions.length === 0}
          rpc={created ? scheduleRpc : undefined}
          onOpenSettings={() => { setGetStartedDismissed(true); dismissGetStarted(); settingsShell.openPanel('models') }}
          onClose={() => { setGetStartedDismissed(true); dismissGetStarted() }}
        />
        <ShortcutShell service={shortcuts} />
        <SettingsPage
          rpc={created ? scheduleRpc : undefined}
          shortcuts={shortcuts}
          open={settingsShell.open}
          activeId={settingsShell.activeId}
          onSelect={settingsShell.select}
          onClose={settingsShell.close}
          invalidations={settingsInvalidations}
        />
      </div>
      <div className="rightbarCol">
        {/* Off-screen keepalive (dsh RightbarRoot semantics): every session
         * whose dock was opened stays mounted and hidden (`active=false`),
         * so its surface, terminal and view state survive session switches;
         * only the selected view renders live. */}
        {panel === 'chat'
          ? dockSessions.map((dockSessionId) => {
              const active = dockSessionId === activeDockSessionId
              const row = state.sessions.rows.find((candidate) => candidate.sessionId === dockSessionId)
              return (
                <div
                  key={dockSessionId}
                  className="rightbarSessionHost"
                  data-right-dock-session={dockSessionId}
                  hidden={active ? undefined : true}
                  style={active ? undefined : { display: 'none' }}
                >
                  {clientRef.current === undefined
                    ? null
                    : row?.origin === 'subagent'
                      ? <div hidden={active ? undefined : true} style={active ? undefined : { display: 'none' }}><SubagentSidebarChat client={clientRef.current} rpc={scheduleRpc} row={row} parentSessionId={row.parentSessionId ?? ''} /></div>
                      : <RightDock
                          client={clientRef.current}
                          rpc={scheduleRpc}
                          subagentRows={state.sessions.rows}
                          streams={terminalStreams}
                          sessionId={dockSessionId}
                          cwd={row?.cwd}
                          applicationOrigin={window.location.origin}
                          plans={active ? submittedPlans : undefined}
                          temporaryPlan={active ? temporaryPlan : undefined}
                          openTab={active ? pendingDockTab : undefined}
                          onOpenTabConsumed={() => { setPendingDockTab(undefined) }}
                          onActivate={(ownerSessionId) => {
                            setDockSessions(sessions => sessions.includes(ownerSessionId) ? sessions : [...sessions, ownerSessionId])
                            setActiveDockSessionId(ownerSessionId)
                            setDockOpen(true)
                          }}
                          onClose={closeDock}
                        />}
                </div>
              )
            })
          : null}
      </div>
      <FeedbackDialog
        controller={feedbackController}
        target={feedback.target}
        onClose={feedback.close}
      />
      {intakeState.dragActive
        ? (
            <DropOverlay
              disabled={!canAcceptDrop}
              limits={imageLimits === undefined
                ? undefined
                : {
                    count: imageLimits.maxImagesPerMessage,
                    size: `${String(Math.round(imageLimits.maxImageBytes / (1024 * 1024)))} MB`,
                  }}
            />
          )
        : null}
      {previewImage === undefined
        ? null
        : (
            <div
              className="dropMask"
              role="dialog"
              aria-label={copyOf('image.original')}
              onClick={() => { setPreviewImage(undefined) }}
            >
              <img
                src={previewImage}
                alt={copyOf('image.original')}
                style={{ maxWidth: '90vw', maxHeight: '90vh', objectFit: 'contain' }}
              />
            </div>
          )}
      <SessionRenameDialog
        request={rename.request}
        settle={rename.settle}
        renameSession={async (sessionId: string, title: string) => {
          await renameSession(scheduleRpc, sessionId, title)
          await refreshSessions()
        }}
      />
      <Toasts lines={state.toasts} />
    </div>
  )
}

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

/** The read-only composer decision (the dsh `selectReadOnlySubagent`):
 * a one-shot child is history, an unknown-mode child must be read first, and a
 * continuable child whose parent is offline cannot be continued. `undefined`
 * keeps the normal composer.
 *
 * The parent-offline arm is keyed on the `subagent` identity projection, which
 * this build serves as `identity ?? null`: a `null` identity is a missing or
 * damaged descriptor, never a claim about the parent's liveness. dsh reads
 * `subagent.parentAvailable`, a host summary fr does not publish, so this
 * build leaves that arm out rather than guessing (PRD 19.2 条 61).
 */
function readOnlyReasonOf(
  row: { readonly origin?: 'subagent' } | undefined,
  identity: unknown,
): ReadOnlyReason | undefined {
  if (row?.origin !== 'subagent') return undefined
  // `undefined` = the capability has not landed yet, `null` = no valid
  // descriptor: BOTH are "the continuation is not known yet", which dsh
  // claims with `reason: 'unknown'` instead of handing back a writable
  // composer for a child the generic prompt face will reject.
  if (identity === undefined || identity === null) return 'unknown'
  if (typeof identity !== 'object') return 'unknown'
  const mode = (identity as Record<string, unknown>).mode
  if (mode === 'one-shot') return 'one-shot'
  if (mode !== 'continuable') return 'unknown'
  return undefined
}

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

/** The exit face factory for the composer seat (the dsh `exitPlanMode`
 * composition: `/plan off` over the interaction API). */
function exitPlanModeFaceFactory(sessionId: string | undefined): (() => Promise<string | null>) | undefined {
  if (sessionId === undefined) return undefined
  return exitPlanModeFace(createInteractionApi(createWebConnectionRpc()), sessionId)
}

/** Adapt a session timeline to the stats fold's row shape (assistant steps
 * carry their turn and usage; a settled tool row's result time follows its call
 * inside the node, which fr's timeline does not time separately, so tool wall
 * time stays 0 — the honest fold the dsh fallback also produces without a
 * `callTime`). */
function timelineFoldRows(timeline: TimelineState): FoldRow[] {
  const rows: FoldRow[] = []
  for (const row of deriveTimeline(timeline.events, timeline.assistant)) {
    const node = row.node
    if (node.kind === 'assistant-step') {
      rows.push({
        kind: 'assistant',
        turn: node.turn,
        ttftMs: null,
        decodeMs: null,
        outputTokens: node.usage?.outputTokens ?? null,
      })
    }
  }
  return rows
}
