/** The web client assembly: the W1-e-2 transport pieces composed into the one
 * application-facing face (W1-e-3).
 *
 * `ClientRemoteEvents` is the only generation source (its `generationSource`
 * drives the `ConnectionController` ladder); the mux client follows each new
 * physical attempt via `onConnected`/`onReconnectRequested`. Business streams
 * (`session/follow`, `session/control`) ride the mux with `waitForReconnect`
 * so an established stream follows a carrier swap without re-driving the
 * ladder — a stream's terminal frame still ends only itself. Waterfalls
 * dispatch to the registered card handler; a delivery no handler claims
 * settles through the transport's own fall-through.
 */

import {
  ClientRemoteEvents,
  ConnectionController,
  RemoteStreamMuxClient,
  openConnectionWebSocket,
  type ConnectionHostInfo,
  type ConnectionRecoveryConfig,
  type ConnectionSinks,
  type ConnectionWebSocket,
  type RpcCaller,
  type WaterfallAnswerer,
} from '../transport/index.ts'
import { ForwardedEventRegistry } from './events.ts'
import { createInteractionApi, createSessionApi, type InteractionApi, type SessionApi } from './rpc.ts'
import { createSessionStreams, type SessionStreams } from './stream.ts'
import { createSessionStatusApi, type SessionStatusApi } from './session-status.ts'
import { createSessionAutoResumeApi, type SessionAutoResumeApi } from './session-auto-resume.ts'
import { createMcpManagerApi, type McpManagerApi } from './mcp.ts'
import type { WorkspaceFollowFrame, WorkspaceStreams } from './workspace.ts'

/** The mux opener type: one authenticated socket per attempt. */
export type MuxOpener = (path: string) => ConnectionWebSocket

/** The mux opener: one authenticated socket per attempt against the page's
 * base URI (the browser socket face; a test injects its own opener). */
function defaultMuxOpener(): MuxOpener {
  return (path: string): ConnectionWebSocket => openConnectionWebSocket(path)
}

/** The forwarded-notification sinks the app layer registers (the registry's
 * two emit routes; recovery-facing sinks ride `ConnectionSinks`). */
export interface NotificationSinks {
  /** The session-list refresh sink (the five `api-session/*` rows). */
  onSessionListEmit?: (event: string, args: readonly unknown[]) => void
  /** Every other live notification sink. */
  onTimelineEmit?: (event: string, args: readonly unknown[]) => void
}

/** One assembled web client. */
export interface WebClient {
  /** The session RPC face. */
  readonly sessions: SessionApi
  /** The interaction/aux RPC face (commands/goals; W3-c). */
  readonly interactions: InteractionApi
  /** The session stream face (follow/control mux consumption + page walk). */
  readonly streams: SessionStreams
  /** The Session reading-status face (`sessionStatus/mark` + follow). */
  readonly sessionStatus: SessionStatusApi
  /** The optional Session auto-resume face (`sessionAutoResume/watch` + decide). */
  readonly sessionAutoResume: SessionAutoResumeApi
  /** The MCP manager management surface (`mcpManager/watch|restart|probe`). */
  readonly mcpManager: McpManagerApi
  /** The workspace follow stream face (baseline + increments). */
  readonly workspaceStreams: WorkspaceStreams
  /** The mux client (timeline streams open here). */
  readonly mux: RemoteStreamMuxClient
  /** The `$events` client (the only generation source). */
  readonly events: ClientRemoteEvents
  /** The forwarded-event registry (subscribes the live rows). */
  readonly registry: ForwardedEventRegistry
  /** The recovery ladder controller. */
  readonly controller: ConnectionController
  /** Register the waterfall card handler (approval/question dispatch). */
  setWaterfallCards(answerer: WaterfallAnswerer | undefined): void
  /** Replace the timeline-notification sink (the goal bar's activation
   * refresh; the notifications sink forwards here when the app has not
   * claimed the job). */
  setTimelineSink(sink: ((event: string, args: readonly unknown[]) => void) | undefined): void
  /** Stop the ladder and drop every registration. */
  dispose(): void
}

/** Assemble the web client over the transport primitives.
 * @param rpc - the unary caller (`createWebConnectionRpc()` in production).
 * @param sinks - connection-lifecycle sinks (state/toast consumers).
 * @param config - recovery timing overrides (defaults come from the fixture).
 * @param notifications - forwarded-notification sinks.
 * @param muxOpener - socket opener override (tests inject a fake carrier).
 */
export function createWebClient(
  rpc: RpcCaller,
  sinks: ConnectionSinks = {},
  config: ConnectionRecoveryConfig = {},
  notifications: NotificationSinks = {},
  muxOpener: MuxOpener = defaultMuxOpener(),
): WebClient {
  const mux = new RemoteStreamMuxClient(muxOpener, true)
  const events = new ClientRemoteEvents(rpc, (endpoint, payload, signal) =>
    mux.open(endpoint, payload, signal))
  let cards: WaterfallAnswerer | undefined
  let timeline: ((event: string, args: readonly unknown[]) => void) | undefined
  let controller: ConnectionController | undefined
  const registry = new ForwardedEventRegistry(
    (event, listener) => events.subscribe(event, listener),
    (event, args) => { notifications.onSessionListEmit?.(event, args) },
    (event, args) => {
      if (timeline !== undefined) timeline(event, args)
      else notifications.onTimelineEmit?.(event, args)
    },
    (delivery) => {
      if (cards !== undefined) cards(delivery)
    },
  )
  controller = new ConnectionController(
    events.generationSource,
    {
      ...sinks,
      onConnected: (host: ConnectionHostInfo) => {
        mux.start()
        sinks.onConnected?.(host)
      },
      onReconnectRequested: () => {
        mux.reconnect()
        sinks.onReconnectRequested?.()
      },
    },
    config,
  )
  return {
    sessions: createSessionApi(rpc),
    interactions: createInteractionApi(rpc),
    streams: createSessionStreams(mux, rpc),
    sessionStatus: createSessionStatusApi(rpc, mux),
    sessionAutoResume: createSessionAutoResumeApi(rpc, mux),
    mcpManager: createMcpManagerApi(rpc, mux),
    workspaceStreams: {
      followWorkspace: (signal) =>
        mux.open('workspace/follow', { args: {} }, signal) as AsyncIterable<WorkspaceFollowFrame>,
    },
    mux,
    events,
    registry,
    controller,
    setWaterfallCards(answerer) {
      cards = answerer
      events.setWaterfallAnswerer(answerer)
    },
    setTimelineSink(sink) {
      timeline = sink
    },
    dispose() {
      void mux.close()
      registry.dispose()
      events.setWaterfallAnswerer(undefined)
      controller.stop()
      events.dispose()
    },
  }
}
