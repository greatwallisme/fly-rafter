import { agentPresetRoster } from '../api/agent-presets.ts'
import { messageFeedbackControllers } from '../api/feedback-controller.ts'
import type { WebClient } from '../api/index.ts'
import { unavailableError } from '../api/errors.ts'
import { ApiError, createWebClient, createWebConnectionRpc, sessionAddressOf } from '../api/index.ts'
import { HISTORY_PAGE_OPTIONS, type SessionEventLike } from '../api/stream.ts'
import type { JobFollowFrame, JobListFrame, JobStreams } from '../api/jobs.ts'
import type { TerminalFrame, TerminalStreams, WebTerminalInfo } from '../api/terminal.ts'
import type { TodoItem } from '../components/TodoPanel.tsx'
import { useImageResolver } from '../components/image-resolver.ts'
import type { SettingsInvalidations } from '../components/settings/SettingsPage.tsx'
import type { AppStore } from '../state/app-store.ts'
import { useProjection } from '../state/hooks.ts'
import { projectionStores } from '../state/projections.ts'
import { usePendingSubmissions } from '../state/submissions.ts'
import { RemoteStreamTerminalError } from '../transport/index.ts'
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'



export interface useSessionStreamInput {
  appStore: AppStore
  state: import("../state/app-store.ts").AppState
  scheduleRpc: import("../transport/rpc.ts").RpcCaller
  dockSessions: readonly string[]
}

export function useSessionStream(input: useSessionStreamInput) {
  const { appStore, state, scheduleRpc, dockSessions } = input

  const clientRef = useRef<WebClient | undefined>(undefined)
  const selectedRef = useRef<string | undefined>(undefined)
  const enteredRef = useRef<string | undefined>(undefined)
  const ackKeyRef = useRef('')

  const jobStreams = useMemo<JobStreams | undefined>(() => {
    const client = clientRef.current
    if (client === undefined) return undefined
    return {
      openJobStream: (endpoint, args, signal) =>
        client.mux.open(endpoint, { args }, signal) as AsyncIterable<JobListFrame | JobFollowFrame>,
    }
    // The client lands once at assembly; the mux face is stable.
  }, [])

  const terminalStreams = useMemo<TerminalStreams>(() => {
    return {
      openTerminalStream: (endpoint, args, signal, uplink) => {
        const client = clientRef.current
        if (client === undefined) throw unavailableError('连接尚未建立')
        return client.mux.open(endpoint, { args }, signal, uplink) as AsyncIterable<TerminalFrame>
      },
      openTerminalWatch: (sessionId, signal) => {
        const client = clientRef.current
        if (client === undefined) throw unavailableError('连接尚未建立')
        return client.mux.open('terminal/watch', { args: { sessionId } }, signal) as AsyncIterable<readonly WebTerminalInfo[]>
      },
    }
  }, [])

  const [created, setCreated] = useState(false)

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

  useEffect(() => {
    const rpc = createWebConnectionRpc()
    const client = createWebClient(rpc, {
      onStateChange: (connection) => { appStore.setConnection(connection) },
      onConnected: () => { appStore.advanceConnectionGeneration() },
    }, {}, {
      onSessionListEmit: (event, args) => {
        if (event === 'api-session/status'
          && typeof args[0] === 'string'
          && typeof args[1] === 'boolean') {
          appStore.setRunningStatus(args[0], args[1])
          return
        }
        void refreshSessions()
      },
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
  }, [appStore])

  // Start the ladder once the client exists (not inside the mount effect:
  // the start must survive StrictMode's double-invoke of this second effect).
  useEffect(() => {
    if (!created) return
    clientRef.current?.controller.start()
    void refreshSessions()
  }, [created])

  const selectedId = state.sessions.selectedId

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
          // The opening window is dsh's standing history page (dsh
          // `events.open(HISTORY_PAGE_OPTIONS)`): at least 50 messages across
          // two `turn/start`s, capped at 500. The bare request would fall back
          // to the backend's unaligned 50-message cut (WEB-04).
          maxMessages: HISTORY_PAGE_OPTIONS.maxMessages,
          turnWindow: HISTORY_PAGE_OPTIONS.turnWindow,
        }, controller.signal)) {
          if (frame.type === 'snapshot') {
            appStore.applySnapshot(sessionId, frame.records.map(record => record.event), frame.cursor, frame.hasMore, frame.requestHeader)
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
  }, [appStore, created, selectedId, connected, dockSessions])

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
  }, [appStore, created, connected])

  useEffect(() => {
    const client = clientRef.current
    if (!created || client === undefined || !connected) return
    const controller = new AbortController()
    void (async () => {
      try {
        for await (const frame of client.sessionStatus.follow(controller.signal)) {
          if (frame.type === 'baseline') {
            appStore.replaceReading(frame.items)
          } else {
            appStore.acceptReading(frame.state)
          }
        }
        if (!controller.signal.aborted) appStore.disconnectReading()
      } catch (error) {
        if (!controller.signal.aborted) {
          appStore.disconnectReading()
          console.error('[session-status] follow failed:', error)
        }
      }
    })()
    return () => {
      controller.abort()
      appStore.disconnectReading()
    }
  }, [appStore, created, connected])

  useEffect(() => {
    if (selectedRef.current !== selectedId) {
      selectedRef.current = selectedId
      enteredRef.current = selectedId
    }
  }, [selectedId])

  useEffect(() => {
    const client = clientRef.current
    if (!created || client === undefined || selectedId === undefined) return
    const row = state.sessions.rows.find((candidate) => candidate.sessionId === selectedId)
    if (row === undefined || row.blank || row.origin === 'subagent') return
    if (!state.reading.ready) return
    const record = state.reading.items[selectedId]
    if (record === undefined || record.completedTurn <= 0) return
    const timeline = state.timelines[selectedId]
    const reached = (timeline?.events ?? []).some((event: SessionEventLike) => {
      if (event.type === 'turn/end') {
        const data = event.data as { turn?: unknown } | undefined
        return typeof data?.turn === 'number' && data.turn >= record.completedTurn
      }
      if (event.type === 'turn/start') {
        const data = event.data as { turn?: unknown } | undefined
        return typeof data?.turn === 'number' && data.turn > record.completedTurn
      }
      return false
    })
    if (!reached) return
    const entered = enteredRef.current === selectedId
    if (!record.manualUnread && record.readTurn >= record.completedTurn) {
      if (entered) enteredRef.current = undefined
      return
    }
    const action = entered
      ? { type: 'read' as const, throughTurn: record.completedTurn }
      : { type: 'acknowledge' as const, throughTurn: record.completedTurn }
    const key = `${selectedId}:${String(record.completedTurn)}:${String(record.readTurn)}:${String(record.manualUnread)}:${String(entered)}`
    if (ackKeyRef.current === key) return
    ackKeyRef.current = key
    void client.sessionStatus.mark(selectedId, action)
      .then(() => { enteredRef.current = undefined })
      .catch(() => { appStore.toast('读取状态更新失败') })
  }, [appStore, created, selectedId, state.reading, state.sessions.rows, state.timelines])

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
  }, [appStore])

  const selectSession = useCallback(async (sessionId: string) => {
    appStore.selectSession(sessionId)
  }, [appStore])

  return {
    clientRef,
    connected,
    created,
    imageResolver,
    inboxProjection,
    jobStreams,
    pendingSubmissions,
    presetOptions,
    queueMutable,
    refreshSessions,
    running,
    selectSession,
    selectedId,
    selectedRow,
    setCreated,
    setPresetOptions,
    settingsInvalidations,
    subagentIdentity,
    terminalStreams,
    todosProjection,
  }
}
