import type { SidebarPanel } from '../components/Sidebar.tsx'
import { useChatPreferences } from '../components/chat-preferences.ts'
import { getStartedDismissedPersisted } from '../components/firstrun/GetStartedDialog.tsx'
import { welcomeAcknowledged } from '../components/firstrun/WelcomeNotice.tsx'
import { readSidebarLayout } from '../components/rightdock/persistence.ts'
import { useSettingsShell } from '../components/settings/SettingsRoot.tsx'
import { WebShortcuts } from '../components/shortcuts/ShortcutShell.tsx'
import { useSidebarCollapse } from '../components/use-sidebar-collapse.ts'
import type { AppStore } from '../state/app-store.ts'
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react'



export interface useWorkspaceShellInput {
  appStore: AppStore
  state: import("../state/app-store.ts").AppState
}

export function useWorkspaceShell(input: useWorkspaceShellInput) {
  const { appStore, state } = input

  const shortcuts = useMemo(() => new WebShortcuts(), [])
  const shortcutCatalog = useSyncExternalStore(shortcuts.catalog.subscribe, shortcuts.catalog.getSnapshot, shortcuts.catalog.getSnapshot)
  const newSessionShortcut = shortcutCatalog.find(row => row.id === 'session.new')

  const [panel, setPanel] = useState<SidebarPanel>('chat')
  // The sidebar collapse rail (A10): the hook owns the collapsed target and
  // the frame's discrete animation window (kept out of the mount effect's way).
  const sidebarCollapse = useSidebarCollapse()
  const { dockOpen, setDockOpen } = sidebarCollapse
  // The conversation header tab (Chat / Trajectory; only meaningful while the
  // conversation panel is the active face). The view is per-session (the dsh
  // conversation store): switching sessions returns to that session's own tab
  // instead of carrying the previous session's Trajectory selection.
  const [conversationTabs, setConversationTabs] = useState<Record<string, string>>({})
  const selectedSessionId = state.sessions.selectedId
  const conversationTabState = selectedSessionId === undefined
    ? 'chat'
    : (conversationTabs[selectedSessionId] ?? 'chat')
  const setConversationTabState = useCallback((tab: string) => {
    if (selectedSessionId === undefined) return
    setConversationTabs((current) => ({ ...current, [selectedSessionId]: tab }))
  }, [selectedSessionId])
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
    const selectedId = state.sessions.selectedId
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

  useEffect(() => {
    if (state.sessions.selectedId === undefined || readSidebarLayout(state.sessions.selectedId) === undefined) return
    openDock()
  }, [state.sessions.selectedId])

  const composerInputRef = useRef<HTMLDivElement | null>(null)

  return {
    activateDockSession,
    activeDockSessionId,
    closeDock,
    codingPreferences,
    composerInputRef,
    conversationTab,
    conversationTabState,
    dockOpen,
    dockSessions,
    getStartedDismissed,
    newSessionShortcut,
    onInspectCall,
    openDock,
    panel,
    pendingDockTab,
    setActiveDockSessionId,
    setConversationTab,
    setConversationTabState,
    setDockOpen,
    setDockSessions,
    setGetStartedDismissed,
    setPanel,
    setPendingDockTab,
    setTemporaryPlan,
    setTrajectoryFocus,
    setWelcomeOpen,
    settingsShell,
    shortcutCatalog,
    shortcuts,
    sidebarCollapse,
    temporaryPlan,
    trajectoryFocus,
    welcomeOpen,
  }
}
