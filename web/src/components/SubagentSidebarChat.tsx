/** Embedded child-session Conversation (dsh ui-subagent/sidebar-chat).
 * Only this host reads the child's live stream; App's primary view consumes
 * the retained timeline instead of opening a duplicate stream for the same id.
 */
import { useCallback, useEffect, useRef, useState, type JSX } from 'react'
import { ChatFlow } from './ChatFlow.tsx'
import { Composer } from './Composer.tsx'
import { appStore } from '../state/app-store.ts'
import { useAppState, useProjection } from '../state/hooks.ts'
import { projectionStores } from '../state/projections.ts'
import { useComposerBase, useComposerBaseActions } from './composer-base/ComposerBase.tsx'
import { workflowMemberAvailable } from './workflow/workflow-run-timeline.ts'
import { ApiError, clientTimeZone, randomUuid, sessionAddressOf } from '../api/index.ts'
import { walkOlderPage } from '../api/history-walk.ts'
import { promptSubagent, interruptSubagent } from '../api/subagents.ts'
import { selectSessionModel } from '../api/model-directory.ts'
import { refreshSessionProjections } from '../api/projection-refresh.ts'
import type { SessionSummaryRow } from '../api/rpc.ts'
import type { RpcCaller } from '../transport/rpc.ts'
import type { WebClient } from '../api/connection.ts'
import { HISTORY_PAGE_OPTIONS } from '../api/stream.ts'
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
  const chipWriteRefreshChain = useRef<Promise<void>>(Promise.resolve())
  const actions = useComposerBaseActions({
    executeCommandLine: line => {
      const target = line.replace(/^\/permission\s+/, '')
      return props.client.interactions.commandsExecute({ agentId: id, line: `/permission ${target}` })
        .then(() => {})
        .catch((error: unknown) => { appStore.toast(error instanceof Error ? error.message : String(error)) })
    },
    selectModel: (provider, model, effort) => {
      // The write promise is the actions' settle signal (the post-write
      // projection read must start after session/selectModel landed).
      return selectSessionModel(props.rpc, id, {
        provider,
        model,
        ...(effort === undefined ? {} : { reasoningEffort: effort }),
      })
        .catch((error: unknown) => { appStore.toast(error instanceof Error ? error.message : String(error)) })
    },
    // The dock chips read the same projection cells; a settled write needs
    // the checkpoint read to see it (the decision-51 read-path discipline,
    // shared with the main composer's actions). The chain serializes one
    // read per write so a coalesced in-flight read cannot answer without
    // the last write.
    refreshAfterWrite: () => {
      chipWriteRefreshChain.current = chipWriteRefreshChain.current
        .then(() => refreshSessionProjections(props.rpc, id, undefined, true).then(() => undefined))
        .catch(() => {})
    },
  })
  const identity = useProjection(id, 'subagent')
  const mode = typeof identity === 'object' && identity !== null ? Reflect.get(identity, 'mode') : undefined
  const address = sessionAddressOf(props.row)
  const addressKey = JSON.stringify(address)
  useEffect(() => {
    const controller = new AbortController()
    void (async () => {
      try {
        for await (const frame of props.client.streams.follow({ address, assistantStream: true, maxMessages: HISTORY_PAGE_OPTIONS.maxMessages, turnWindow: HISTORY_PAGE_OPTIONS.turnWindow }, controller.signal)) {
          if (frame.type === 'snapshot') {
            appStore.applySnapshot(id, frame.records.map(record => record.event), frame.cursor, frame.hasMore)
            projectionStores.store(id).applyCached(frame.projections.values)
          } else if (frame.type === 'event') appStore.appendEvent(id, frame.event)
          else appStore.appendAssistant(id, frame.frame)
        }
        if (!controller.signal.aborted) appStore.setTimelineTerminal(id)
      } catch (error) { if (!controller.signal.aborted) setBusyError(error instanceof Error ? error.message : String(error)) }
    })()
    return () => { controller.abort() }
  }, [id, props.client, addressKey])
  // The dock chat's own load-earlier walk (the dsh Conversation face mounts
  // the seat on hasMore alone — the retained subagent chat is that same
  // face, so its truncated timeline loads older pages the same way). One
  // synchronous in-flight ref guards the walk.
  const [loadEarlierPending, setLoadEarlierPending] = useState(false)
  const loadOlderInFlight = useRef(false)
  const loadEarlier = useCallback(async (): Promise<boolean> => {
    if (loadOlderInFlight.current || !timeline.hasMore) return false
    const firstSeq = timeline.events[0]?.seq
    loadOlderInFlight.current = true
    setLoadEarlierPending(true)
    try {
      const page = await walkOlderPage({ address, cursor: timeline.cursor, firstSeq })
      if (page === undefined) return false
      if (appStore.timeline(id).events[0]?.seq !== firstSeq) return false
      appStore.prependEarlier(id, page.events, page.hasMore)
      return true
    } catch (error) {
      const reason = error instanceof ApiError ? `${error.code}: ${error.message}` : String(error)
      appStore.toast(`更早的历史加载失败：${reason}`)
      return false
    } finally {
      loadOlderInFlight.current = false
      setLoadEarlierPending(false)
    }
  }, [address, id, timeline])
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
        onLoadEarlier={() => { void loadEarlier() }}
        loadEarlierPending={loadEarlierPending}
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
          base={{ permissionLabel: composerBase.permissionLabelText, permissionSelectedValue: composerBase.permissionValue,
            permissionOptions: composerBase.permissionOptions,
            modelLabel: composerBase.modelLabelText, modelSelectedId: composerBase.modelSelectedId,
            modelEffort: composerBase.modelEffort,
            modelOptions: composerBase.modelOptions,
            onPickPermission: actions.onPickPermission, onPickModel: actions.onPickModel }} />}
  </div>
}
