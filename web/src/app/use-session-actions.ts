import type { WebClient } from '../api/index.ts'
import type { WebShortcuts } from '../components/shortcuts/ShortcutShell.tsx'
import { useGoalLive } from './use-goal-live.ts'
import { useSessionCommands } from './use-session-commands.ts'
import { useSessionDrafts } from './use-session-drafts.ts'
import { useSessionPresets } from './use-session-presets.ts'
import { useSessionRows } from './use-session-rows.ts'
import { useSessionShortcuts } from './use-session-shortcuts.ts'

export { parseImageLimits } from './use-session-drafts.ts'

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

/** Composition root for the session action hooks; preserves the flat API
 * consumed by AppView while each focused hook owns one responsibility. */
export function useSessionActions(input: useSessionActionsInput) {
  const { clientRef, composerInputRef, connected, created, newSessionShortcut, presetOptions, queueMutable, refreshSessions, running, scheduleRpc, selectedId, shortcuts } = input

  const drafts = useSessionDrafts({ clientRef, created, selectedId })
  const presets = useSessionPresets({ clientRef, presetOptions, refreshSessions, scheduleRpc })
  useSessionShortcuts({
    composerInputRef,
    newSession: presets.newSession,
    newSessionShortcut,
    queueMutable,
    running,
    scheduleRpc,
    shortcuts,
  })
  const rows = useSessionRows({ refreshSessions, scheduleRpc })
  const commands = useSessionCommands({
    clientRef,
    imageLimits: drafts.imageLimits,
    refreshSessions,
    registryRef: drafts.registryRef,
    running,
    scheduleRpc,
    setDrafts: drafts.setDrafts,
  })
  const goal = useGoalLive({ clientRef, connected, created, selectedId })

  return {
    ...drafts,
    ...presets,
    ...rows,
    ...commands,
    ...goal,
  }
}
