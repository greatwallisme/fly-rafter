/** Embedded child-session Conversation (dsh ui-subagent/sidebar-chat).
 * Only this host reads the child's live stream; App's primary view consumes
 * the retained timeline instead of opening a duplicate stream for the same id.
 */
import { useCallback, useEffect, useState, type JSX } from 'react'
import { ChatFlow } from './ChatFlow.tsx'
import { Composer } from './Composer.tsx'
import { appStore } from '../state/app-store.ts'
import { useAppState, useProjection } from '../state/hooks.ts'
import { projectionStores } from '../state/projections.ts'
import { useComposerBase, useComposerBaseActions } from './composer-base/ComposerBase.tsx'
import { workflowMemberAvailable } from './workflow/workflow-run-timeline.ts'
import { clientTimeZone, randomUuid, sessionAddressOf } from '../api/index.ts'
import { promptSubagent, interruptSubagent } from '../api/subagents.ts'
import { selectSessionModel } from '../api/model-directory.ts'
import type { SessionSummaryRow } from '../api/rpc.ts'
import type { RpcCaller } from '../transport/rpc.ts'
import type { WebClient } from '../api/connection.ts'
export function SubagentSidebarChat(props: {
  readonly client: WebClient, readonly rpc: RpcCaller
  readonly row: SessionSummaryRow, readonly parentSessionId: string
}): JSX.Element {
  const id = props.row.sessionId
  const state = useAppState()
  const timeline = state.timelines[id] ?? { events: [], assistant: [], cursor: 0, hasMore: false }
  const [busyError, setBusyError] = useState<string>()
  const [prompting, setPrompting] = useState(false)
  const composerBase = useComposerBase({ rpc: props.rpc, sessionId: id })
  const actions = useComposerBaseActions({ executeCommandLine: line => {
    const target = line.replace(/^\/permission\s+/, '')
    void props.client.interactions.commandsExecute({ agentId: id, line: `/permission ${target}` })
  }, selectModel: (provider, model) => { void selectSessionModel(props.rpc, id, { provider, model }) } })
  const identity = useProjection(id, 'subagent')
  const mode = typeof identity === 'object' && identity !== null ? Reflect.get(identity, 'mode') : undefined
  const address = sessionAddressOf(props.row)
  const addressKey = JSON.stringify(address)
  useEffect(() => {
    const controller = new AbortController()
    void (async () => {
      try {
        for await (const frame of props.client.streams.follow({ address, assistantStream: true }, controller.signal)) {
          if (frame.type === 'snapshot') {
            const current = appStore.timeline(id)
            appStore.setTimeline(id, { ...current, events: frame.records.map(record => record.event), cursor: frame.cursor, hasMore: frame.hasMore })
            projectionStores.store(id).applyCached(frame.projections.values)
          } else if (frame.type === 'event') appStore.appendEvent(id, frame.event)
          else appStore.appendAssistant(id, frame.frame)
        }
        if (!controller.signal.aborted) appStore.setTimelineTerminal(id)
      } catch (error) { if (!controller.signal.aborted) setBusyError(error instanceof Error ? error.message : String(error)) }
    })()
    return () => { controller.abort() }
  }, [id, props.client, addressKey])
  const running = props.row.running
  const openWorkflowMember = useCallback((childId: string) => { appStore.selectSession(childId) }, [])
  const workflowMemberAvailability = useCallback(
    (childId: string) => workflowMemberAvailable(state.sessions.rows, id, childId),
    [state.sessions.rows, id],
  )
  return <div className="subagentSidebarChat" data-sidebar-chat="">
    <div className="subagentSidebarChatFlow">
      <ChatFlow
        sessionId={id}
        timeline={timeline}
        cwd={props.row.cwd}
        onOpenWorkflowMember={openWorkflowMember}
        workflowMemberAvailable={workflowMemberAvailability}
      />
    </div>
    {mode === 'one-shot' || identity === null
      ? <div role="status" className="subagentComposer">一次性子智能体只读，可在这里查看完整执行记录。</div>
      : <Composer sessionId={id} connection={state.connection.state} busyError={busyError} prompting={prompting} running={running}
          onPrompt={async text => {
            if (text.trim() === '') return false
            setPrompting(true); setBusyError(undefined)
            try {
              await promptSubagent(props.rpc, { requestId: randomUuid(), parentSessionId: props.parentSessionId,
                childSessionId: id, mode: 'continuable', delivery: running ? 'steer' : 'queue', content: [text], clientTimeZone: clientTimeZone() })
              return true
            } catch (error) { setBusyError(error instanceof Error ? error.message : String(error)); return false }
            finally { setPrompting(false) }
          }} onCancel={() => { void interruptSubagent(props.rpc, id, props.parentSessionId).catch(error => setBusyError(error instanceof Error ? error.message : String(error))) }}
          base={{ permissionLabel: composerBase.permissionLabelText, permissionOptions: composerBase.permissionOptions,
            modelLabel: composerBase.modelLabelText, modelOptions: composerBase.modelOptions,
            onPickPermission: actions.onPickPermission, onPickModel: actions.onPickModel }} />}
  </div>
}
