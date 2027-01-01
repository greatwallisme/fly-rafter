/** The composed Fly Rafter web application (composition root). */

import { useMemo, type JSX } from 'react'
import { AppView } from './app/AppView.tsx'
import { useWorkspaceShell } from './app/use-workspace-shell.ts'
import { useSessionStream } from './app/use-session-stream.ts'
import { useSessionActions } from './app/use-session-actions.ts'
import { useApprovalQuestionBridge } from './app/use-approval-question-bridge.ts'
import { useSessionSurface } from './app/use-session-surface.tsx'
import { useAutoResume } from './app/use-auto-resume.ts'
import { useAppState } from './state/hooks.ts'
import { appStore } from './state/app-store.ts'
import { createWebConnectionRpc } from './api/index.ts'

export { isNewSessionShortcut } from './app/shortcuts.ts'
export { parseImageLimits } from './app/use-session-actions.ts'

/** The composed application. */
export function App(): JSX.Element {
  const state = useAppState()
  const scheduleRpc = useMemo(() => createWebConnectionRpc(), [])
  const shell = useWorkspaceShell({ appStore, state })
  const stream = useSessionStream({ appStore, state, scheduleRpc, ...shell })
  const autoResume = useAutoResume({
    clientRef: stream.clientRef,
    created: stream.created,
    connected: stream.connected,
  })
  const actions = useSessionActions({
    appStore,
    scheduleRpc,
    ...shell,
    ...stream,
    // A shortcut-created session shows the conversation face from any panel (WEB-08).
    onSessionCreated: () => { shell.setPanel('chat') },
  })
  const bridge = useApprovalQuestionBridge({ appStore, ...stream })
  const surface = useSessionSurface({ appStore, state, scheduleRpc, ...shell, ...stream, ...actions, ...bridge })
  const view = { appStore, state, scheduleRpc, ...shell, ...stream, ...autoResume, ...actions, ...bridge, ...surface }
  return <AppView view={view} />
}
