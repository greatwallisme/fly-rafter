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

import { useCallback, useEffect, useRef, useState, type JSX } from 'react'
import {
  createWebClient,
  createWebConnectionRpc,
  ApiError,
  clientTimeZone,
  sessionAddress,
  randomUuid,
  type WebClient,
} from './api/index.ts'
import { RemoteStreamTerminalError } from './transport/index.ts'
import { appStore } from './state/app-store.ts'
import { useAppState } from './state/hooks.ts'
import { ChatFlow } from './components/ChatFlow.tsx'
import { Composer } from './components/Composer.tsx'
import { ApprovalCard, QuestionCard } from './components/QuestionComposer.tsx'
import { Sidebar } from './components/Sidebar.tsx'
import { Toasts } from './components/Toasts.tsx'
import type { WaterfallDelivery } from './transport/index.ts'

/** The composed application. */
export function App(): JSX.Element {
  const state = useAppState()
  const clientRef = useRef<WebClient | undefined>(undefined)
  const [created, setCreated] = useState(false)
  const [busyError, setBusyError] = useState<string | undefined>(undefined)
  const [prompting, setPrompting] = useState(false)

  // One client per mounted tree; the disposer stops the ladder and drops
  // every registration (StrictMode's mount/unmount/mount exercises this).
  // Answerer replacement settles pending deliveries through the transport's
  // stale-delivery path; the store cards they left unsettled are failed
  // closed here so no ghost card outlives its delivery.
  useEffect(() => {
    const rpc = createWebConnectionRpc()
    const client = createWebClient(rpc, {
      onStateChange: (connection) => { appStore.setConnection(connection) },
    }, {}, {
      onSessionListEmit: () => { void refreshSessions() },
    })
    // The mux carrier must run before any generation can open (the `$events`
    // stream itself rides the mux): start once here, reconnect per attempt
    // through the ladder's sinks.
    client.mux.start()
    clientRef.current = client
    setCreated(true)
    return () => {
      setCreated(false)
      clientRef.current = undefined
      client.dispose()
      appStore.failOpenWaterfalls()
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
  const connected = state.connection === 'connected'

  // The timeline consumption loop: one follow stream per selected session,
  // snapshot first, live frames appended, terminal recorded (never
  // reconnected). A carrier-class failure before the first frame (the ladder
  // still handshaking) leaves the timeline non-terminal: the loop re-runs
  // once the connection lands.
  useEffect(() => {
    const client = clientRef.current
    if (!created || client === undefined || selectedId === undefined) return
    if (!connected) return
    const controller = new AbortController()
    const sessionId = selectedId
    void (async () => {
      try {
        for await (const frame of client.streams.follow({
          address: sessionAddress(sessionId),
          assistantStream: true,
        }, controller.signal)) {
          if (frame.type === 'snapshot') {
            const current = appStore.timeline(sessionId)
            appStore.setTimeline(sessionId, {
              ...current,
              events: frame.records.map((record) => record.event),
              hasMore: frame.hasMore,
            })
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
  }, [created, selectedId, connected])

  // The control stream: opened per connection so projection replacement
  // frames keep flowing. This slice consumes neither baseline rows nor
  // projection frames (the plan panel lands in W3); the loop only guards a
  // poison frame from killing the stream silently by recording the terminal.
  useEffect(() => {
    const client = clientRef.current
    if (!created || client === undefined || !connected) return
    const controller = new AbortController()
    void (async () => {
      try {
        for await (const frame of client.streams.control(controller.signal)) {
          void frame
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

  const newSession = useCallback(async () => {
    const client = clientRef.current
    if (client === undefined) return
    try {
      const createdSession = await client.sessions.create({})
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
  }, [refreshSessions])

  const submitPrompt = useCallback(async (text: string) => {
    const client = clientRef.current
    const sessionId = appStore.getSnapshot().sessions.selectedId
    if (client === undefined || sessionId === undefined) return
    if (prompting) return
    setBusyError(undefined)
    setPrompting(true)
    try {
      await client.sessions.prompt({
        requestId: randomUuid(),
        sessionId,
        mode: 'queue',
        content: [{ type: 'text', text }],
        clientTimeZone: clientTimeZone(),
      })
    } catch (error) {
      if (error instanceof ApiError) {
        setBusyError(`${error.code}: ${error.message}`)
      } else {
        setBusyError(String(error))
      }
    } finally {
      setPrompting(false)
    }
  }, [prompting])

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
  const answerApproval = useCallback((eventId: string, decision: 'allowed-once' | 'rejected') => {
    const card = appStore.getSnapshot().approvals.find((row) => row.eventId === eventId)
    if (card?.reply === undefined) return
    appStore.settleApproval(eventId, decision)
    try {
      card.reply({ kind: 'result', value: { answer: decision } })
    } catch {
      appStore.settleApproval(eventId, 'unavailable')
      appStore.toast('approval: the answer could not be delivered')
    }
  }, [])

  const answerQuestion = useCallback((eventId: string, answers: readonly { id: string, selected: string[] }[]) => {
    const card = appStore.getSnapshot().questions.find((row) => row.eventId === eventId)
    if (card?.reply === undefined) return
    appStore.settleQuestion(eventId, 'answered')
    try {
      card.reply({ kind: 'result', value: { answers } })
    } catch {
      appStore.settleQuestion(eventId, 'unavailable')
      appStore.toast('question: the answer could not be delivered')
    }
  }, [])

  const selectedTimeline = state.timelines[selectedId ?? ''] ?? {
    events: [],
    hasMore: false,
    assistant: [],
    terminal: undefined,
  }
  const activeApproval = [...state.approvals].reverse().find((card) => card.settled === undefined)
    ?? state.approvals[state.approvals.length - 1]
  const activeQuestion = [...state.questions].reverse().find((card) => card.settled === undefined)
    ?? state.questions[state.questions.length - 1]
  const selectedRow = state.sessions.rows.find((row) => row.sessionId === selectedId)
  const running = selectedRow?.running === true

  return (
    <div className="frame" id="frame">
      <Sidebar
        rows={state.sessions.rows}
        selectedId={selectedId}
        error={state.sessions.error}
        onSelect={(sessionId) => { void selectSession(sessionId) }}
        onNewSession={() => { void newSession() }}
        onSearch={undefined}
      />
      <div className="centerCol">
        <div className="convRoot" id="convRoot" data-phase="active">
          <div className="body">
            <div className="scrollBody" data-conversation-scroll="" id="convScroll">
              <div className="viewArea chatFrame" id="viewChat">
                <ChatFlow sessionId={selectedId} timeline={selectedTimeline} />
                <div className="toBottomSlot" id="toBottomSlot" hidden>
                  <button type="button" className="toBottom" aria-label="回到底部" id="toBottomBtn">
                    <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true"><path d="m3.5 6 4.5 4.5L12.5 6" strokeLinecap="round" strokeLinejoin="round" /></svg>
                  </button>
                </div>
              </div>
            </div>
            <div className="composerSeat" data-composer-seat="">
              {activeApproval !== undefined
                ? <ApprovalCard card={activeApproval} onAnswer={answerApproval} />
                : null}
              {activeQuestion !== undefined
                ? <QuestionCard card={activeQuestion} onAnswer={answerQuestion} />
                : null}
              <Composer
                sessionId={selectedId}
                connection={state.connection}
                busyError={busyError}
                prompting={prompting}
                running={running}
                onPrompt={(text) => { void submitPrompt(text) }}
                onCancel={() => { void cancelRun() }}
              />
            </div>
          </div>
        </div>
      </div>
      <Toasts lines={state.toasts} />
    </div>
  )
}
