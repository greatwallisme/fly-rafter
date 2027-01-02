import type { useWorkspaceShell } from './use-workspace-shell.ts'
import type { useSessionStream } from './use-session-stream.ts'
import type { useSessionActions } from './use-session-actions.ts'
import type { useApprovalQuestionBridge } from './use-approval-question-bridge.ts'
import type { useSessionSurface } from './use-session-surface.tsx'
import type { UseAutoResumeResult } from './use-auto-resume.ts'
import type { AppState, AppStore } from '../state/app-store.ts'
import type { RpcCaller } from '../transport/rpc.ts'

export type AppViewState = {
  appStore: AppStore
  state: AppState
  scheduleRpc: RpcCaller
} & ReturnType<typeof useWorkspaceShell>
  & ReturnType<typeof useSessionStream>
  & ReturnType<typeof useSessionActions>
  & ReturnType<typeof useApprovalQuestionBridge>
  & ReturnType<typeof useSessionSurface>
  & UseAutoResumeResult

import { copyOf } from '../api/attachment-copy.ts'
import type { GoalViewValue } from '../api/index.ts'
import { createInteractionApi, createWebConnectionRpc } from '../api/index.ts'
import { updateSessionQueue } from '../api/queue.ts'
import { renameSession } from '../api/session-actions.ts'
import { DropOverlay } from '../components/AttachmentRail.tsx'
import { ChatFlow } from '../components/ChatFlow.tsx'
import { Composer } from '../components/Composer.tsx'
import { FeedbackDialog } from '../components/FeedbackActions.tsx'
import { HeroShell, HeroWorkspaceRow } from '../components/HeroShell.tsx'
import { JobMenu } from '../components/JobMenu.tsx'
import { ScheduleCatalog } from '../components/ScheduleCatalog.tsx'
import type { ConversationView } from '../components/SessionHeader.tsx'
import { SessionHeader } from '../components/SessionHeader.tsx'
import { RecoveryCard } from '../components/session-auto-resume/RecoveryCard.tsx'
import { Sidebar } from '../components/Sidebar.tsx'
import { SubagentLineage, SubagentReadOnlyComposer } from '../components/SubagentLineage.tsx'
import { SubagentSidebarChat } from '../components/SubagentSidebarChat.tsx'
import { Toasts } from '../components/Toasts.tsx'
import { TodoPanel } from '../components/TodoPanel.tsx'
import { ApprovalSeat } from '../components/approval/ApprovalSeat.tsx'
import { AutomationPanel } from '../components/automation/AutomationPanel.tsx'
import { conversationT } from '../components/conversation-locale.ts'
import { GetStartedDialog, dismissGetStarted } from '../components/firstrun/GetStartedDialog.tsx'
import { WelcomeNotice } from '../components/firstrun/WelcomeNotice.tsx'
import { GoalBar, goalActionsFor } from '../components/goal/GoalBar.tsx'
import { exitPlanModeFace } from '../components/plan/PlanChip.tsx'
import { PluginsMainPanel } from '../components/plugins/PluginsMainPanel.tsx'
import { selectSettingsSection } from '../components/settings/SettingsRoot.tsx'
import { QuestionSeat } from '../components/questions/QuestionSeat.tsx'
import { QueueDock } from '../components/queue/QueueDock.tsx'
import { PLAN_KIND, RightDock, TERMINAL_KIND } from '../components/rightdock/RightDock.tsx'
import { SessionRenameDialog } from '../components/session-actions/rows.tsx'
import { SettingsPage } from '../components/settings/SettingsPage.tsx'
import { ShortcutShell } from '../components/shortcuts/ShortcutShell.tsx'
import { ContextMeter } from '../components/stats/ContextMeter.tsx'
import { SessionStatsPills } from '../components/stats/StatsPills.tsx'
import { subagentChatAddress } from '../components/subagent-chat-address.ts'
import { TrajectoryPane } from '../components/trajectory/TrajectoryPane.tsx'
import { workflowMemberAvailable } from '../components/workflow/workflow-run-timeline.ts'
import { requestTerminalFocus } from '../components/terminal-roster.ts'
import { useComposerHeight } from './use-composer-height.ts'
import { useTerminalOpener } from './use-terminal-opener.ts'
import type { JSX } from 'react'
import { useCallback, useMemo, useState } from 'react'

const CENTER_VIEWS: readonly ConversationView[] = [
  { id: 'chat', label: '对话' },
  { id: 'trajectory', label: '轨迹' },
]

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

/** The exit face factory for the composer seat (the dsh `exitPlanMode`
 * composition: `/plan off` over the interaction API). */
function exitPlanModeFaceFactory(sessionId: string | undefined): (() => Promise<string | null>) | undefined {
  if (sessionId === undefined) return undefined
  return exitPlanModeFace(createInteractionApi(createWebConnectionRpc()), sessionId)
}

export function AppView({ view }: { view: AppViewState }): JSX.Element {
  const { appStore, activateDockSession, activeDockSessionId, answerApproval, answerQuestion, attachQuestionWait, attachmentSeat, autoResumeDecide, autoResumeView, branchAt, busyError, canAcceptDrop, cancelRun, clientRef, closeDock, composerBase, composerBaseActions, composerInputRef, convScrollRef, conversationTab, created, dockOpen, dockSessions, feedback, feedbackController, followingTail, getStartedDismissed, goalLive, headerMode, headerParentTitle, headerTitle, hero, imageLimits, imageResolver, inboxProjection, intakeState, jobStreams, loadEarlier, loadEarlierSession, loadOlderTrajectory, loadQueueImage, messageActions, newSession, newSessionShortcut, onInspectCall, openDock, openFile, openPlan, panel, pendingDockTab, pendingSubmissions, phase, pickStagedPreset, planProjection, preferences, previewImage, prompting, queueMutable, readOnlyReason, refreshSessions, rename, resolveQuestionCallId, returnToBottom, rowActions, rowMenu, running, scheduleRpc, selectSession, selectedId, selectedRow, selectedTimeline, setActiveDockSessionId, setConversationTab, setDockOpen, setDockSessions, setGetStartedDismissed, setGoalLive, setPanel, setPendingDockTab, setPreviewImage, setTemporaryPlan, setTrajectoryFocus, setWelcomeOpen, settingsInvalidations, settingsShell, shortcuts, sidebarCollapse, slash, stagedPreset, state, statsFallback, submitPrompt, submittedPlans, temporaryPlan, terminalStreams, todosProjection, trajectoryFocus, turnFoot, turnProducedPaths, visiblePresetOptions, welcomeOpen } = view
  useComposerHeight(convScrollRef, panel, selectedId)
  const openWorkflowMember = useCallback((childId: string) => {
    void selectSession(childId)
    setPanel('chat')
  }, [selectSession, setPanel])
  const workflowMemberAvailability = useCallback(
    (childId: string) => workflowMemberAvailable(state.sessions.rows, selectedId, childId),
    [state.sessions.rows, selectedId],
  )
  // The hero workspace picker's open flag (WEB-05/10): the chip button and
  // the inert composer card raise the same menu (the dsh ConversationContent
  // picker state), and a pick creates the session in that workspace.
  const [workspacePickerOpen, setWorkspacePickerOpen] = useState(false)
  const pickWorkspace = useCallback(async (workspaceId: string) => {
    // A refusal surfaces through newSession's toast; re-raising reverts the
    // seat's pending echo.
    await newSession(undefined, workspaceId)
  }, [newSession])
  // The dsh `AgentTerminalOpener`: a running Agent terminal surfaced by the
  // roster watch opens the dock's terminal page focused on its identity.
  const openAgentTerminal = useCallback((dockSessionId: string, terminalId: string) => {
    requestTerminalFocus(dockSessionId, terminalId)
    openDock()
    setPendingDockTab({ kind: TERMINAL_KIND, contentId: 'sidebar://terminal', title: '终端' })
  }, [openDock, setPendingDockTab])
  useTerminalOpener(terminalStreams, state.connection.state === 'connected', selectedId, openAgentTerminal)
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
        onNewSession={() => {
          // The sidebar's New Session is the conversation entry (WEB-08):
          // the panel flips only after the create commits — newSession
          // raises on every failure arm (with its toast), so a refused
          // create leaves the user on the panel they were on.
          void newSession().then(() => { setPanel('chat') }).catch(() => {})
        }}
        onSearch={undefined}
        panel={panel}
        onPanel={setPanel}
        onOpenTerminal={() => {
          if (selectedId === undefined) {
            appStore.toast('请先选择一个会话')
            return
          }
          // The right dock only renders on the chat face; the terminal entry
          // is global, so return to chat before opening the dock.
          setPanel('chat')
          openDock()
          setPendingDockTab({ kind: TERMINAL_KIND, contentId: 'sidebar://terminal?new=1', title: '终端' })
        }}
        onOpenSettings={() => { settingsShell.openPanel('appearance') }}
        onOpenFeedback={() => { appStore.toast('反馈：请通过 composer 的 /feedback 对具体回复评分') }}
        rowActions={rowActions}
        rowMenu={(row, membership) => rowMenu(row, membership)}
        workspaceStreams={created ? clientRef.current?.workspaceStreams : undefined}
        workspaceConnected={state.connection.state === 'connected'}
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
                    onNewTask={() => { setPanel('chat'); void newSession().catch(() => {}) }}
                    onOpenSession={(sessionId) => { void selectSession(sessionId); setPanel('chat') }}
                  />
                </div>
              )
            : (
                <div className="convRoot" id="convRoot" data-phase={phase}>
                  <SessionHeader
                    title={headerTitle}
                    parentTitle={headerParentTitle}
                    subagent={selectedRow?.origin === 'subagent'}
                    hideChrome={hero}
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
                      {!hero && panel === 'chat' && conversationTab === 'trajectory'
                        ? (
                            <div className="viewArea trajectoryFrame" id="viewTrajectory">
                              <TrajectoryPane events={selectedTimeline.events} frames={selectedTimeline.assistant} requestHeader={selectedTimeline.requestHeader} hasMore={selectedTimeline.hasMore} imageResolver={imageResolver} loadOlder={loadOlderTrajectory} viewRequest={trajectoryFocus === null ? null : { view: 'trajectory', focus: trajectoryFocus }} onViewRequestConsumed={() => { setTrajectoryFocus(null) }} />
                            </div>
                          )
                        : null}
                      {hero
                        ? (
                            <div className="composerStack composerHero">
                              <HeroShell />
                              <HeroWorkspaceRow
                                sessionId={selectedId}
                                cwd={selectedRow?.cwd}
                                modeLabel={headerMode}
                                presetOptions={visiblePresetOptions}
                                stagedPreset={stagedPreset}
                                onPickPreset={pickStagedPreset}
                                pickerOpen={workspacePickerOpen}
                                onPickerOpenChange={setWorkspacePickerOpen}
                                onPickWorkspace={pickWorkspace}
                                rpc={scheduleRpc}
                              />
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
                                onOpenWorkflowMember={openWorkflowMember}
                                workflowMemberAvailable={workflowMemberAvailability}
                                onLoadEarlier={() => { void loadEarlier() }}
                                loadEarlierPending={loadEarlierSession !== null && loadEarlierSession === selectedId}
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
                            inbox={inboxProjection as import('../components/queue/QueueDock.tsx').InboxState | undefined}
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
                        {conversationTab === 'chat'
                          ? (
                            <>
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
                                        permissionSelectedValue: composerBase.permissionValue,
                                        modelLabel: composerBase.modelLabelText,
                                        modelOptions: composerBase.modelOptions,
                                        modelSelectedId: composerBase.modelSelectedId,
                                        modelEffort: composerBase.modelEffort,
                                        onPickPermission: composerBaseActions.onPickPermission,
                                        onPickModel: composerBaseActions.onPickModel,
                                      }}
                                      workspaceTrigger={selectedId === undefined
                                        ? { onRequestWorkspace: () => { setWorkspacePickerOpen(true) } }
                                        : undefined}
                                      workspacePickerOpen={workspacePickerOpen}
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
                            </>
                          )
                          : null}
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
          onSelect={(id) => {
            selectSettingsSection(id, settingsShell.select, settingsShell.close, () => { setPanel('plugins') })
          }}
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
      <RecoveryCard
        view={autoResumeView}
        decide={autoResumeDecide}
        openSession={(sessionId) => { void selectSession(sessionId); setPanel('chat') }}
      />
      <Toasts lines={state.toasts} />
    </div>
  )
}
