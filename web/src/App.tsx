/** The composed Fly Rafter web application (composition root). */

import { useMemo, type JSX } from 'react'
import { AppView } from './app/AppView.tsx'
import { useWorkspaceShell } from './app/use-workspace-shell.ts'
import { useSessionStream } from './app/use-session-stream.ts'
import { useSessionActions } from './app/use-session-actions.ts'
import { useApprovalQuestionBridge } from './app/use-approval-question-bridge.ts'
import { useSessionSurface } from './app/use-session-surface.tsx'
import { useAppState } from './state/hooks.ts'
import { createWebConnectionRpc } from './api/index.ts'

export { isNewSessionShortcut } from './app/shortcuts.ts'
export { parseImageLimits } from './app/use-session-actions.ts'

/** The composed application. */
export function App(): JSX.Element {
  const state = useAppState()
  const scheduleRpc = useMemo(() => createWebConnectionRpc(), [])
  const shell = useWorkspaceShell({ state })
  const stream = useSessionStream({ state, scheduleRpc, ...shell })
  const actions = useSessionActions({ scheduleRpc, ...shell, ...stream })
  const bridge = useApprovalQuestionBridge({ ...stream })
  const surface = useSessionSurface({ state, scheduleRpc, ...shell, ...stream, ...actions, ...bridge })
  const view = { state, scheduleRpc, ...shell, ...stream, ...actions, ...bridge, ...surface }
  return <AppView view={view} />
}
