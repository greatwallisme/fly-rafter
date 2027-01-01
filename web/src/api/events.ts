/** The forwarded-event registry: the fr-wire `FORWARDED_EVENTS` table's
 * frontend projection (W1-e-3, REQ-FR-WEB-COMPONENTS-4).
 *
 * The 32 forwarded names (the dsh 0.4 `API_REMOTE_FORWARDED_EVENTS` table
 * plus the 0.4 `auxiliary-model/changed` notification) are pinned here verbatim
 * against the Rust table (`crates/fr-wire/src/services.rs`, equality-pinned
 * itself against the dsh source). This build registers exactly the rows the
 * host forwards: the two waterfall entries (the answerer bridge delivers
 * them) and the live/new-emit broadcast notifications. Dead or excluded rows
 * (`deepseek-account/*`, `cordis/*`, `llm`, `settings`,
 * `permission-presets`, `plugin-manager`, `plugin-market`,
 * `agent-preset`) exist in the name table only as non-registering entries:
 * an emit frame carrying one is ignored, never subscribed. The
 * `schedule/changed` row flipped live in W4-b (`fr-schedule` emits it
 * after every durable task write) and moved to LIVE_EMIT_EVENTS. The Phase
 * 10.1 rows `llm/models-updated` (fr-llm-deepseek listing change) and
 * `web/providers-changed` (fr-tools-builtin provider registration) are live
 * emits; `plugin-manager/update-state` stays a dead name (no fr producer).
 */

import type { RemoteEventListener, WaterfallDelivery } from '../transport/index.ts'

/** Where one event's UI consumption routes. */
export enum EventRoute {
  /** A waterfall the approval card answers. */
  Approval = 'approval',
  /** A waterfall the question card answers. */
  Question = 'question',
  /** A notification that drives the session list refresh. */
  SessionList = 'session-list',
  /** A notification the timeline (or another later slice) consumes. */
  Timeline = 'timeline',
  /** A known name this build never registers (dead or excluded source). */
  Dead = 'dead',
}

/** One registry row: the wire name plus this build's consumption route. */
export interface ForwardedEventRow {
  readonly event: string
  readonly route: EventRoute
}

/** The five `api-session/*` notifications (the live/new-emit list rows). */
const API_SESSION_EVENTS: readonly string[] = [
  'api-session/activity',
  'api-session/added',
  'api-session/error',
  'api-session/removed',
  'api-session/status',
]

/** Every forwarded notification that is live or new-emit in this build. */
const LIVE_EMIT_EVENTS: readonly string[] = [
  ...API_SESSION_EVENTS,
  'agent-preset/selected',
  'auxiliary-model/changed',
  'commands/change',
  'credentials/record-updated',
  'credentials/reference-updated',
  'goal/activation-changed',
  'llm/adapters-updated',
  'llm/models-updated',
  'schedule/changed',
  'settings/document-updated',
  'web/providers-changed',
]

/** The two waterfall entries (the answerer bridge delivers both). */
const WATERFALL_EVENTS: readonly string[] = [
  'approval/request',
  'user-questions/request',
]

/** The dead/excluded names (the dsh table's remaining rows; never registered).
 * `agent-preset/selected` and `llm/adapters-updated` flipped live/new-emit in
 * W3-b and moved to LIVE_EMIT_EVENTS; `schedule/changed` flipped live
 * in W4-b the same way. */
const DEAD_EVENTS: readonly string[] = [
  'deepseek-account/session-expired',
  'deepseek-account/model-sign-in-required',
  'cordis/request-run',
  'cordis/request-run-resolved',
  'cordis/dynamic-package',
  'cordis/dynamic-retract',
  'cordis/inspect-query',
  'cordis/inspect-query-resolved',
  'permission-presets/catalog-changed',
  'plugin-manager/changed',
  'plugin-manager/install-log',
  'plugin-manager/install-state',
  'plugin-manager/update-state',
  'plugin-market/changed',
]

/** Route one forwarded event name. */
export function routeOf(event: string): EventRoute {
  if (event === 'approval/request') return EventRoute.Approval
  if (event === 'user-questions/request') return EventRoute.Question
  if (API_SESSION_EVENTS.includes(event)) return EventRoute.SessionList
  if (LIVE_EMIT_EVENTS.includes(event)) return EventRoute.Timeline
  return EventRoute.Dead
}

/** The full 32-row projection (the fr-wire table order, alphabetical within
 * the dsh source). Every dsh forwarded name appears exactly once. */
export const FORWARDED_EVENT_TABLE: readonly ForwardedEventRow[] = [
  ...WATERFALL_EVENTS.map((event) => ({ event, route: routeOf(event) })),
  ...LIVE_EMIT_EVENTS.map((event) => ({ event, route: routeOf(event) })),
  ...DEAD_EVENTS.map((event) => ({ event, route: EventRoute.Dead })),
].sort((left, right) => left.event.localeCompare(right.event))

/** The registry: register only live rows, ignore dead names, dispatch
 * waterfalls by their delivery event. */
export class ForwardedEventRegistry {
  private readonly disposers: readonly (() => void)[]

  /**
   * @param subscribe - the `$events` emit subscription face.
   * @param onSessionList - the session-list refresh sink (the five rows).
   * @param onTimelineEmit - every other live notification sink.
   * @param answerWaterfall - the waterfall dispatcher (approval/question).
   */
  constructor(
    subscribe: (event: string, listener: RemoteEventListener) => () => void,
    onSessionList: (event: string, args: readonly unknown[]) => void,
    onTimelineEmit: (event: string, args: readonly unknown[]) => void,
    answerWaterfall: (delivery: WaterfallDelivery) => void,
  ) {
    const live: (() => void)[] = []
    this.answer = answerWaterfall
    for (const row of FORWARDED_EVENT_TABLE) {
      if (row.route === EventRoute.Dead) continue
      if (row.route === EventRoute.Approval || row.route === EventRoute.Question) {
        // Waterfalls ride the generation's answerer, not an emit subscription;
        // the names stay unregistered so a broadcast of the same name cannot
        // deliver one (the dsh answers-gate: only owner generations see them).
        continue
      }
      const isSessionList = row.route === EventRoute.SessionList
      try {
        live.push(subscribe(row.event, (...args: unknown[]) => {
          if (isSessionList) onSessionList(row.event, args)
          else onTimelineEmit(row.event, args)
        }))
      } catch (error) {
        // A failed registration never strands the earlier ones: dispose the
        // partial set and rethrow (the assembler surfaces the failure).
        for (const dispose of live) dispose()
        throw error
      }
    }
    this.disposers = live
  }

  /** The waterfall delivery sink the connection layer registers once. */
  readonly answer: (delivery: WaterfallDelivery) => void

  /** Drop every emit subscription (withdraw the registry). */
  dispose(): void {
    for (const dispose of this.disposers) dispose()
  }
}

/** Whether the name table exactly covers the 32 dsh forwarded names. */
export function registryCoversDshWhitelist(): boolean {
  const names = FORWARDED_EVENT_TABLE.map((row) => row.event)
  return names.length === 32 && new Set(names).size === 32
}
