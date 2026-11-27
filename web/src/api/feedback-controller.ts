/** The per-session message-feedback object layer (W5-e-3; the dsh
 * `ui-message-feedback/client/controller.ts` transcribed).
 *
 * One controller backs every per-message control in a session, so a single
 * list read seeds them all. The Host owns per-item compare-and-set: every
 * mutation carries the version this controller last observed, and a
 * `version-conflict` reply carries the authoritative item, so a lost race
 * reconciles from the reply itself instead of refetching the whole session.
 * Mutations serialize behind each other so a queued operation always compares
 * against the committed version.
 */

import type { RpcCaller } from '../transport/rpc.ts'
import {
  describeFeedbackCode,
  messageFeedbackDelete,
  messageFeedbackList,
  messageFeedbackPut,
  type FeedbackRecord,
  type MessageFeedbackItem,
  type MessageFeedbackRating,
} from './feedback.ts'

/** The load state of the one list read that seeds every control. */
export type MessageFeedbackStatus = 'cold' | 'loading' | 'ready' | 'error'

/** The immutable view published to every control in one session. */
export interface MessageFeedbackView {
  readonly status: MessageFeedbackStatus
  /** The current item per message, keyed by the addressed message id. */
  readonly items: ReadonlyMap<string, MessageFeedbackItem>
  /** The reason the last load failed; cleared by the next success. */
  readonly error: string | null
}

/** The rejected branch shared by every settled action. */
export interface MessageFeedbackActionFailure {
  readonly ok: false
  readonly error: { readonly code: string, readonly message: string }
}

/** The settled action shape the message controls render. */
export type MessageFeedbackActionResult = { readonly ok: true } | MessageFeedbackActionFailure

const EMPTY_ITEMS: ReadonlyMap<string, MessageFeedbackItem> = new Map()

const INITIAL_VIEW: MessageFeedbackView = Object.freeze({
  status: 'cold',
  items: EMPTY_ITEMS,
  error: null,
})

const OK: MessageFeedbackActionResult = Object.freeze({ ok: true })

const DISPOSED: MessageFeedbackActionFailure = Object.freeze({
  ok: false,
  error: Object.freeze({ code: 'disposed', message: 'feedback controller is disposed' }),
})

/** Build the rejected branch for one business failure code. */
function fail(code: string): MessageFeedbackActionFailure {
  return { ok: false, error: { code, message: describeFeedbackCode(code) } }
}

/** Build the rejected branch carrying one transport message verbatim. */
function failed(error: { readonly code: string, readonly message: string }): MessageFeedbackActionFailure {
  return { ok: false, error: { code: error.code, message: error.message } }
}

/** Run one carrier call, turning a thrown transport failure into the business
 * envelope's rejected arm (`code: 'carrier'`). Without this, a network failure
 * inside `rate`/`retract`/`load` would reject the returned promise — the
 * caller's `.then` has no rejection handler, so the click would vanish
 * silently and the rejection would surface as an unhandled console error. */
interface CarrierRejection {
  readonly ok: false
  readonly error: { readonly code: 'carrier', readonly message: string }
}

async function carrierGuard<T extends { readonly ok: boolean }>(
  call: () => Promise<T>,
): Promise<T | CarrierRejection> {
  try {
    return await call()
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error)
    return { ok: false, error: { code: 'carrier', message } }
  }
}

/** Whether one rejected arm is the carrier guard's (so its message is the
 * transport's own text, not a business code to pass through `describe`). */
function isCarrier(failure: { readonly ok: boolean, readonly error?: unknown }): failure is CarrierRejection {
  if (failure.ok) return false
  const error = failure.error
  return typeof error === 'object' && error !== null
    && (error as { readonly code?: unknown }).code === 'carrier'
    && typeof (error as { readonly message?: unknown }).message === 'string'
}

/** The controller's read surface (the dsh `HostObservable` shape). */
export interface MessageFeedbackObservable {
  readonly getSnapshot: () => MessageFeedbackView
  readonly subscribe: (listener: () => void) => () => void
}

/** Per-session feedback object layer. */
export class MessageFeedbackController implements MessageFeedbackObservable {
  private view: MessageFeedbackView = INITIAL_VIEW
  private readonly listeners = new Set<() => void>()
  private loadPromise: Promise<MessageFeedbackActionResult> | null = null
  private operationTail: Promise<void> = Promise.resolve()
  private disposed = false

  constructor(
    private readonly rpc: RpcCaller,
    private readonly sessionId: string,
  ) {}

  /** Return the cached immutable view. */
  getSnapshot = (): MessageFeedbackView => this.view

  /** Subscribe to view replacement; returns the disposer. */
  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener)
    return () => { this.listeners.delete(listener) }
  }

  /** Load once; a failed load stays retryable. */
  ensure(): Promise<MessageFeedbackActionResult> {
    if (this.view.status === 'ready') return Promise.resolve(OK)
    return this.refresh()
  }

  /** Re-read the authoritative list, collapsing concurrent callers onto one
   * in-flight read. This is the unserialized seed read. */
  refresh(): Promise<MessageFeedbackActionResult> {
    if (this.loadPromise !== null) return this.loadPromise
    this.publish({ status: 'loading', items: this.view.items, error: null })
    const pending = this.load()
    this.loadPromise = pending
    return pending.finally(() => { this.loadPromise = null })
  }

  /** Create or replace one message's feedback against the observed version.
   * The item stores exactly `entry`: an entry without a note or category
   * replaces whatever the stored item carried. */
  rate(messageId: string, rating: MessageFeedbackRating, entry: FeedbackRecord = {}): Promise<MessageFeedbackActionResult> {
    return this.mutate(async () => {
      const observed = this.view.items.get(messageId)
      const carried = await carrierGuard(() => messageFeedbackPut(
        this.rpc,
        this.sessionId,
        messageId,
        rating,
        entry,
        observed?.version ?? null,
      ))
      if (!carried.ok) {
        const error = carried.error
        if (error?.code === 'version-conflict') {
          this.commit(messageId, currentItemOf(error))
        }
        // A carrier failure keeps the transport's own message (the guard put
        // it there); a business failure maps through the dsh `describe`.
        return isCarrier(carried) ? failed(carried.error) : fail(error?.code ?? 'carrier')
      }
      this.commit(messageId, carried.value)
      return OK
    })
  }

  /** Retract one message's matching committed rating. The serialized operation
   * rechecks the current item and becomes a no-op when another operation
   * already changed or removed it. */
  retract(messageId: string, rating: MessageFeedbackRating): Promise<MessageFeedbackActionResult> {
    return this.mutate(async () => {
      const observed = this.view.items.get(messageId)
      if (observed === undefined || observed.rating !== rating) return OK
      const carried = await carrierGuard(() =>
        messageFeedbackDelete(this.rpc, this.sessionId, messageId, observed.version))
      if (!carried.ok) {
        const error = carried.error
        if (error?.code === 'version-conflict') {
          this.commit(messageId, currentItemOf(error))
        }
        return isCarrier(carried) ? failed(carried.error) : fail(error?.code ?? 'carrier')
      }
      this.commit(messageId, null)
      return OK
    })
  }

  /** Drop subscribers and refuse further work when the owning surface unloads. */
  dispose(): void {
    this.disposed = true
    this.listeners.clear()
  }

  /** Fetch the whole sidecar and publish it as the seeded view. */
  private async load(): Promise<MessageFeedbackActionResult> {
    let carried
    try {
      carried = await messageFeedbackList(this.rpc, this.sessionId)
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error)
      if (!this.disposed) this.publish({ status: 'error', items: this.view.items, error: message })
      return failed({ code: 'carrier', message })
    }
    if (this.disposed) return OK
    if (!carried.ok) {
      // A malformed failure envelope (no `error`) is a carrier-level defect,
      // not a business code: report it as such instead of dereferencing
      // `undefined` and losing the load entirely.
      const error = carried.error
      if (isCarrier(carried)) {
        this.publish({ status: 'error', items: this.view.items, error: carried.error.message })
        return failed(carried.error)
      }
      const code = error?.code ?? 'carrier'
      this.publish({ status: 'error', items: this.view.items, error: describeFeedbackCode(code) })
      return fail(code)
    }
    const items = new Map<string, MessageFeedbackItem>()
    for (const item of carried.value.items) items.set(item.messageId, item)
    this.publish({ status: 'ready', items, error: null })
    return OK
  }

  /** Serialize one mutation behind this session's prior mutation so queued
   * operations always compare against the committed version. */
  private mutate(operation: () => Promise<MessageFeedbackActionResult>): Promise<MessageFeedbackActionResult> {
    const guarded = async (): Promise<MessageFeedbackActionResult> => {
      if (this.disposed) return DISPOSED
      const loaded = await this.ensure()
      if (!loaded.ok) return loaded
      // Disposal can land while the seeding read is in flight; refuse the
      // wire call if it did.
      if (this.disposed) return DISPOSED
      return await operation()
    }
    const result = this.operationTail.then(guarded, guarded)
    this.operationTail = result.then(() => undefined)
    return result
  }

  /** Replace one message's entry, keeping every other entry's identity. */
  private commit(messageId: string, item: MessageFeedbackItem | null): void {
    const items = new Map(this.view.items)
    if (item === null) items.delete(messageId)
    else items.set(messageId, item)
    this.publish({ status: 'ready', items, error: null })
  }

  /** Replace the view and contain subscriber failures at the boundary. */
  private publish(view: MessageFeedbackView): void {
    this.view = Object.freeze(view)
    for (const listener of this.listeners) {
      try {
        listener()
      } catch {
        // A throwing subscriber must not break the others.
      }
    }
  }
}

/** The authoritative current item from a version-conflict failure (the dsh
 * `result.error.current`), or `null` when no item exists. */
function currentItemOf(error: { readonly [field: string]: unknown }): MessageFeedbackItem | null {
  const current = error.current
  if (typeof current !== 'object' || current === null || Array.isArray(current)) return null
  const record = current as Record<string, unknown>
  if (typeof record.messageId !== 'string') return null
  if (record.rating !== 'positive' && record.rating !== 'negative') return null
  if (typeof record.version !== 'string') return null
  const item: {
    messageId: string
    rating: MessageFeedbackRating
    version: string
    createdAt: number
    updatedAt: number
    note?: string
    category?: MessageFeedbackItem['category']
  } = {
    messageId: record.messageId,
    rating: record.rating,
    version: record.version,
    createdAt: typeof record.createdAt === 'number' ? record.createdAt : 0,
    updatedAt: typeof record.updatedAt === 'number' ? record.updatedAt : 0,
  }
  if (typeof record.note === 'string') item.note = record.note
  if (typeof record.category === 'string') item.category = record.category as MessageFeedbackItem['category']
  return item
}

/** The one controller per session (shared by every message control and the
 * dialog). */
export class MessageFeedbackControllers {
  private readonly controllers = new Map<string, MessageFeedbackController>()

  /** The controller for one session; created on first use. */
  for(sessionId: string, rpc: RpcCaller): MessageFeedbackController {
    let controller = this.controllers.get(sessionId)
    if (controller === undefined) {
      controller = new MessageFeedbackController(rpc, sessionId)
      this.controllers.set(sessionId, controller)
    }
    return controller
  }

  /** Drop every controller (the surface teardown). */
  disposeAll(): void {
    for (const controller of this.controllers.values()) controller.dispose()
    this.controllers.clear()
  }
}

/** The process-wide controller registry (one per surface; the dsh
 * `FeedbackSurface` owns a pair per session). */
export const messageFeedbackControllers = new MessageFeedbackControllers()
