import type { WebClient } from '../api/index.ts'
import type { WebShortcuts } from '../components/shortcuts/ShortcutShell.tsx'
import type { AppStore } from '../state/app-store.ts'
import { useGoalLive } from './use-goal-live.ts'
import { useSessionCommands } from './use-session-commands.ts'
import { useSessionDrafts } from './use-session-drafts.ts'
import { useSessionPresets } from './use-session-presets.ts'
import { useSessionRows } from './use-session-rows.ts'
import { useSessionShortcuts } from './use-session-shortcuts.ts'

export { parseImageLimits } from './use-session-drafts.ts'

export interface useSessionActionsInput {
  appStore: AppStore
  clientRef: import("react").MutableRefObject<WebClient | undefined>
  composerInputRef: import("react").MutableRefObject<HTMLDivElement | null>
  connected: boolean
  created: boolean
  newSessionShortcut: import("../components/shortcuts/types.ts").ShortcutCatalogEntry | undefined
  /** The conversation-panel flip the shortcut-created session shows (WEB-08). */
  onSessionCreated: () => void
  presetOptions: readonly { readonly id: string; readonly name?: string; readonly description?: string; readonly isDefault?: boolean; }[] | undefined
  queueMutable: boolean
  refreshSessions: () => Promise<void>
  running: boolean
  scheduleRpc: import("../transport/rpc.ts").RpcCaller
  selectedId: string | undefined
  shortcuts: WebShortcuts
}

/** Composition root for the session action hooks; preserves the flat API
 * consumed by AppView while each focused hook owns one responsibility. */
export function useSessionActions(input: useSessionActionsInput) {
  const { appStore, clientRef, composerInputRef, connected, created, newSessionShortcut, presetOptions, queueMutable, refreshSessions, running, scheduleRpc, selectedId, shortcuts } = input

  const drafts = useSessionDrafts({ appStore, clientRef, created, selectedId })
  const presets = useSessionPresets({ appStore, clientRef, presetOptions, refreshSessions, scheduleRpc })
  useSessionShortcuts({
    appStore,
    composerInputRef,
    newSession: presets.newSession,
    newSessionShortcut,
    onSessionCreated: () => input.onSessionCreated(),
    queueMutable,
    running,
    scheduleRpc,
    shortcuts,
  })
  const rows = useSessionRows({ appStore, refreshSessions, scheduleRpc })
  const commands = useSessionCommands({
    appStore,
    clientRef,
    imageLimits: drafts.imageLimits,
    refreshSessions,
    registryRef: drafts.registryRef,
    running,
    scheduleRpc,
    setDrafts: drafts.setDrafts,
  })
  const goal = useGoalLive({ appStore, clientRef, connected, created, selectedId })

  return {
    ...drafts,
    ...presets,
    ...rows,
    ...commands,
    ...goal,
  }
}
