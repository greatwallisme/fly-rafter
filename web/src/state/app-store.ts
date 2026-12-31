/** The application store (W1-e-3): one plain observable state tree with
 * `useSyncExternalStore` bindings. No state library — a snapshot object,
 * copy-on-write updates, and subscriber notification.
 *
 * State slices:
 * - `sessions`: the backend-ordered list rows and the selected session id
 * - `timeline`: per-session assembled timeline (snapshot records, live
 *   events, terminal/error state)
 * - `connection`: the recovery-ladder state ('connecting'|'connected'|
 *   'disconnected')
 * - `waterfalls`: the approval/question cards (at most one delivery each;
 *   unavailable states render from settled entries)
 * - `toasts`: transient surface lines
 */

import type { SessionSummaryRow } from '../api/rpc.ts'
import type { AssistantStreamFrame, SessionEventLike } from '../api/stream.ts'
import type { SessionReadState } from '../api/session-status.ts'

/** The connection ladder state. */
export type ConnectionState = 'connecting' | 'connected' | 'disconnected'
export interface ConnectionPhase {
  readonly state: ConnectionState
  readonly generation: number
}

/** One approval card entry (settled cards keep their terminal presentation). */
export interface ApprovalCardState {
  readonly eventId: string
  readonly request: Readonly<Record<string, unknown>>
  readonly settled: 'allowed-once' | 'rejected' | 'unavailable' | undefined
  /** The delivery's reply face (posted to `$events/result` by the transport). */
  readonly reply: ((outcome: JsonOutcome) => void) | undefined
}

/** The outcome shape the transport's `WaterfallDelivery.reply` accepts. */
export type JsonOutcome =
  | { readonly kind: 'result', readonly value?: unknown }
  | { readonly kind: 'next' }
  | { readonly kind: 'rejected', readonly error: { readonly name: string, readonly message: string } }

/** One question card entry. */
export interface QuestionCardState {
  readonly eventId: string
  readonly request: Readonly<Record<string, unknown>>
  readonly settled: 'answered' | 'unavailable' | undefined
  readonly reply: ((outcome: JsonOutcome) => void) | undefined
}

/** One toast line. */
export interface ToastLine {
  readonly id: number
  readonly text: string
}

/** One session's assembled timeline. */
export interface TimelineState {
  /** Backend-ordered durable events (snapshot records then live frames). */
  readonly events: readonly SessionEventLike[]
  /** The opening snapshot's log cursor (the `session/page` walk's fixed cut;
   * 0 before the first snapshot lands). */
  readonly cursor: number
  /** Whether an earlier page exists (from the snapshot or latest page walk). */
  readonly hasMore: boolean
  /** The live assistant frames consumed in order (start/chunk/end). */
  readonly assistant: readonly AssistantStreamFrame[]
  /** Terminal presentation: set when the stream ended or failed. */
  readonly terminal: { readonly error?: string } | undefined
  /** The latest `request/header` before the snapshot window (the trajectory
   * schema seed when the window cut omitted the initial header). */
  readonly requestHeader?: SessionEventLike
}

/** The whole application state snapshot. */
export interface AppState {
  readonly connection: ConnectionPhase
  readonly sessions: {
    readonly rows: readonly SessionSummaryRow[]
    readonly selectedId: string | undefined
    readonly error: string | undefined
  }
  /** The host reading records (`sessionStatus/follow`) and its ready flag. */
  readonly reading: {
    readonly items: Readonly<Record<string, SessionReadState>>
    readonly ready: boolean
  }
  /** Live running facts from `api-session/status` (preserves unlisted rows). */
  readonly running: Readonly<Record<string, boolean>>
  readonly timelines: Readonly<Record<string, TimelineState>>
  readonly approvals: readonly ApprovalCardState[]
  readonly questions: readonly QuestionCardState[]
  readonly toasts: readonly ToastLine[]
}

/** The initial snapshot. */
export function initialAppState(): AppState {
  return {
    connection: { state: 'connecting', generation: 0 },
    sessions: { rows: [], selectedId: undefined, error: undefined },
    reading: { items: {}, ready: false },
    running: {},
    timelines: {},
    approvals: [],
    questions: [],
    toasts: [],
  }
}

/** A timeline with no entries (an empty log renders empty, not fabricated). */
export function emptyTimeline(): TimelineState {
  return { events: [], cursor: 0, hasMore: false, assistant: [], terminal: undefined }
}

/** The plain observable store: replace-and-notify over copy-on-write updates. */
export class AppStore {
  private state: AppState = initialAppState()
  private readonly listeners = new Set<() => void>()
  private toastSeq = 0

  /** The current snapshot (stable until the next `update`). */
  getSnapshot(): AppState {
    return this.state
  }

  /** Subscribe to snapshot replacements; returns the disposer. */
  subscribe(listener: () => void): () => void {
    this.listeners.add(listener)
    return () => {
      this.listeners.delete(listener)
    }
  }

  /** Apply one partial update over the current snapshot and notify. */
  update(patch: Partial<AppState>): void {
    this.state = { ...this.state, ...patch }
    for (const listener of this.listeners) listener()
  }

  /** Replace the connection state. */
  setConnection(state: ConnectionState): void {
    this.update({ connection: { ...this.state.connection, state } })
  }

  /** Marks one successful physical socket generation (including a reconnect
   * whose connection label remains `connected`). Terminal attach consumes this
   * explicit revision rather than guessing from a label flip. */
  advanceConnectionGeneration(): void {
    this.update({ connection: { ...this.state.connection, generation: this.state.connection.generation + 1 } })
  }

  /** Replace the session list rows (backend order preserved verbatim).
   * Restores the previously selected listed conversation after a real reload;
   * dsh's session navigation reads its persisted selection after both lists
   * settle rather than dropping into an unrelated blank conversation. */
  setSessionRows(rows: readonly SessionSummaryRow[]): void {
    let selectedId = this.state.sessions.selectedId
    if (selectedId === undefined && typeof localStorage !== 'undefined') {
      try {
        const stored: unknown = JSON.parse(localStorage.getItem('fr.sessions.current') ?? 'null')
        if (typeof stored === 'object' && stored !== null && 'sessionId' in stored) {
          const saved = stored.sessionId
          if (typeof saved === 'string' && rows.some(row => row.sessionId === saved)) selectedId = saved
        }
      } catch {
        // Blocked/corrupt browser storage leaves the in-memory selection usable.
      }
    }
    const running = { ...this.state.running }
    for (const row of rows) {
      if (row.origin !== 'subagent') running[row.sessionId] = row.running
    }
    this.update({ sessions: { ...this.state.sessions, rows, selectedId }, running })
  }

  /** Replace the reading table from a follow baseline (the whole table is
   * authoritative; a reconnect starts from a fresh baseline). */
  replaceReading(items: readonly SessionReadState[]): void {
    const byId: Record<string, SessionReadState> = {}
    for (const item of items) byId[item.sessionId] = item
    this.update({ reading: { items: byId, ready: true } })
  }

  /** Accept one whole-record reading change. */
  acceptReading(state: SessionReadState): void {
    this.update({
      reading: {
        ready: this.state.reading.ready,
        items: { ...this.state.reading.items, [state.sessionId]: state },
      },
    })
  }

  /** Mark the reading table disconnected (carrier loss; records stay visible
   * but marks are refused until the next baseline lands). */
  disconnectReading(): void {
    if (!this.state.reading.ready) return
    this.update({ reading: { ...this.state.reading, ready: false } })
  }

  /** Apply one live `api-session/status` fact to the table and the matching
   * list row (no list refetch needed for a status-only event). */
  setRunningStatus(sessionId: string, running: boolean): void {
    const rows = this.state.sessions.rows.map(row =>
      row.sessionId === sessionId ? { ...row, running } : row)
    this.update({
      running: { ...this.state.running, [sessionId]: running },
      sessions: { ...this.state.sessions, rows },
    })
  }

  /** Merge one refreshed projection block into a session row (the dsh
   * `refreshProjections` summary update: blankness follows the refreshed
   * `sessionListMetadata`). */
  applySessionProjectionValues(sessionId: string, values: Readonly<Record<string, unknown>>): void {
    const rows = this.state.sessions.rows.map((row) => {
      if (row.sessionId !== sessionId) return row
      const metadata = values.sessionListMetadata
      const blank = typeof metadata === 'object' && metadata !== null
        && typeof (metadata as { blank?: unknown }).blank === 'boolean'
        ? (metadata as { blank: boolean }).blank
        : row.blank
      return {
        ...row,
        blank,
        projections: {
          kind: row.projections?.kind ?? 'cached',
          asOfSeq: row.projections?.asOfSeq ?? 0,
          values,
        },
      }
    })
    this.update({ sessions: { ...this.state.sessions, rows } })
  }

  /** Record a session-list read failure (the backend code verbatim). */
  setSessionError(error: string | undefined): void {
    this.update({ sessions: { ...this.state.sessions, error } })
  }

  /** Select one session (the timeline slice is created lazily and empty). */
  selectSession(sessionId: string | undefined): void {
    const timelines = { ...this.state.timelines }
    if (sessionId !== undefined && timelines[sessionId] === undefined) {
      timelines[sessionId] = emptyTimeline()
    }
    this.update({
      sessions: { ...this.state.sessions, selectedId: sessionId },
      timelines,
    })
    if (typeof localStorage !== 'undefined') {
      try {
        localStorage.setItem('fr.sessions.current', JSON.stringify(sessionId === undefined ? {} : { sessionId }))
      } catch {
        // Storage failures never block ordinary in-memory navigation.
      }
    }
  }

  /** Replace one session's timeline slice. */
  setTimeline(sessionId: string, timeline: TimelineState): void {
    this.update({ timelines: { ...this.state.timelines, [sessionId]: timeline } })
  }

  /** Read one session's timeline slice (empty when absent). */
  timeline(sessionId: string | undefined): TimelineState {
    if (sessionId === undefined) return emptyTimeline()
    return this.state.timelines[sessionId] ?? emptyTimeline()
  }

  /** Append one durable event to one session's timeline. */
  appendEvent(sessionId: string, event: SessionEventLike): void {
    const current = this.timeline(sessionId)
    this.setTimeline(sessionId, { ...current, events: [...current.events, event] })
  }

  /** Prepend one earlier history page's records (the `session/page` walk back),
   * dropping any record the live log already holds. */
  prependEarlier(sessionId: string, events: readonly SessionEventLike[], hasMore: boolean): void {
    const current = this.timeline(sessionId)
    const seen = new Set(current.events.map((event) => event.seq))
    const fresh = events.filter((event) => !seen.has(event.seq))
    this.setTimeline(sessionId, { ...current, events: [...fresh, ...current.events], hasMore })
  }

  /** Apply one follow snapshot window, re-attaching the older pages the
   * reader already loaded (the WEB-04 `session/page` walk). dsh's Session
   * object stays resident across view switches, so its loaded pages survive
   * a re-open; fr re-subscribes per selection and re-attaches them here —
   * the resident records below the snapshot window keep their place in
   * front, and `hasMore` stays the resident chain's own answer (a chain
   * reaching seq 0 knows there is nothing below it). */
  applySnapshot(
    sessionId: string,
    events: readonly SessionEventLike[],
    cursor: number,
    hasMore: boolean,
    requestHeader?: SessionEventLike,
  ): void {
    const current = this.timeline(sessionId)
    const snapshotFirst = events[0]?.seq
    const older = snapshotFirst === undefined
      ? []
      : current.events.filter((event) => event.seq < snapshotFirst)
    const mergedHasMore = older.length > 0
      ? (current.events[0]?.seq === 0 ? false : current.hasMore)
      : hasMore
    this.setTimeline(sessionId, {
      ...current,
      events: [...older, ...events],
      cursor,
      hasMore: mergedHasMore,
      requestHeader,
    })
  }

  /** Append one assistant stream frame to one session's timeline. */
  appendAssistant(sessionId: string, frame: AssistantStreamFrame): void {
    const current = this.timeline(sessionId)
    this.setTimeline(sessionId, { ...current, assistant: [...current.assistant, frame] })
  }

  /** Mark one session's timeline terminal (the stream ended or failed). */
  setTimelineTerminal(sessionId: string, error?: string): void {
    const current = this.timeline(sessionId)
    this.setTimeline(sessionId, { ...current, terminal: error === undefined ? {} : { error } })
  }

  /** Add one approval card (replacing any prior card with the same id). */
  putApproval(card: ApprovalCardState): void {
    const approvals = [...this.state.approvals.filter((row) => row.eventId !== card.eventId), card]
    this.update({ approvals })
  }

  /** Settle one approval card (the terminal presentation replaces the live one). */
  settleApproval(eventId: string, settled: NonNullable<ApprovalCardState['settled']>): void {
    const approvals = this.state.approvals.map((row) =>
      row.eventId === eventId ? { ...row, settled } : row)
    this.update({ approvals })
  }

  /** Fail every still-unsettled waterfall card to `unavailable` (the
   * fail-closed presentation for deliveries whose answerer is gone). */
  failOpenWaterfalls(): void {
    const approvals = this.state.approvals.map((row) =>
      row.settled === undefined ? { ...row, settled: 'unavailable' as const, reply: undefined } : row)
    const questions = this.state.questions.map((row) =>
      row.settled === undefined ? { ...row, settled: 'unavailable' as const, reply: undefined } : row)
    this.update({ approvals, questions })
  }

  /** Add one question card (replacing any prior card with the same id). */
  putQuestion(card: QuestionCardState): void {
    const questions = [...this.state.questions.filter((row) => row.eventId !== card.eventId), card]
    this.update({ questions })
  }

  /** Settle one question card. */
  settleQuestion(eventId: string, settled: NonNullable<QuestionCardState['settled']>): void {
    const questions = this.state.questions.map((row) =>
      row.eventId === eventId ? { ...row, settled } : row)
    this.update({ questions })
  }  /** Push one toast line; it auto-expires after `ms` (the sample's 2600). */
  toast(text: string, ms = 2600): void {
    const id = ++this.toastSeq
    this.update({ toasts: [...this.state.toasts, { id, text }] })
    setTimeout(() => {
      this.update({ toasts: this.state.toasts.filter((line) => line.id !== id) })
    }, ms)
  }
}

/** The module-singleton store the React tree binds to (one per page). */
export const appStore = new AppStore()
