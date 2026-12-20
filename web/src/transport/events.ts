/** Client owner for forwarded remote event subscriptions and deliveries (a
 * line-level transcription of dsh 687f282e
 * `api/gateway/src/client/remote-events.ts`; the cordis Context/typert faces
 * collapse to a local listener registry and an injected answerer callback, the
 * single-project adaptation the appendix authorizes: fr's web client has no
 * multi-agent Context tree, so a waterfall frame is delivered to the registered
 * answerer for its event name). */

import { domainError, transportError } from '../api/errors.ts'
import {
  isRemoteJsonValue,
} from './json-value.ts'
import { randomUuid } from './uuid.ts'
import {
  REMOTE_EVENT_RESULT_ENDPOINT,
  REMOTE_EVENT_STREAM_ENDPOINT,
  REMOTE_EVENT_STREAM_PAYLOAD,
} from './protocol.ts'
import type {
  RemoteEventCancellationFrame,
  RemoteEventDownlinkFrame,
  RemoteEventEmitFrame,
  RemoteEventInvocationFrame,
} from './events-frames.ts'
import type { ConnectionGenerationSource, ConnectionHostInfo, RpcCaller } from './api-types.ts'

/** Open the gateway-internal forwarded-event stream on the selected carrier. */
export type RemoteEventStreamOpener = (
  endpoint: string,
  payload: unknown,
  signal: AbortSignal,
) => AsyncIterable<unknown>

/** One subscribed listener after its event-specific signature is erased. */
export type RemoteEventListener = (...args: unknown[]) => unknown

/** Transport outcome after one listener chain either claims or delegates. */
export type RemoteEventReplyOutcome =
  | { readonly kind: 'result', readonly value?: unknown }
  | { readonly kind: 'next' }
  | { readonly kind: 'rejected', readonly error: RemoteEventRejection }

/** Error fields retained when a client listener rejects a host waterfall. */
export interface RemoteEventRejection {
  readonly name: string
  readonly message: string
  readonly code?: string
  readonly details?: unknown
}

/** One pending agent-scoped waterfall delivered to a client generation. */
export interface WaterfallDelivery {
  readonly event: string
  readonly eventId: string
  readonly agentId: string
  readonly request: Readonly<Record<string, unknown>>
  readonly signal: AbortSignal
  /** Resolve the delivery with one outcome; the transport posts it to `$events/result`. */
  reply(outcome: RemoteEventReplyOutcome): void
}

/** The UI answerer face: deliver one waterfall frame to a component. */
export type WaterfallAnswerer = (delivery: WaterfallDelivery) => void

/** Own listener registrations, generation pumping, waterfall dispatch, and HTTP replies. */
export class ClientRemoteEvents {
  private readonly listeners = new Map<string, Set<RemoteEventListener>>()
  private readonly pendingDeliveries = new Map<string, (outcome: RemoteEventReplyOutcome) => void>()
  private withdrawn = false
  private answerer: WaterfallAnswerer | undefined
  private activeGeneration: Promise<void> | undefined

  /**
   * @param connection - connection carrier used for the HTTP result calls.
   * @param openStream - selected stream opener (the mux client's `open`).
   */
  constructor(
    private readonly connection: RpcCaller,
    private readonly openStream: RemoteEventStreamOpener,
  ) {}

  /** The generation source for the recovery ladder: `$events` is the only one. */
  get generationSource(): ConnectionGenerationSource {
    return this.runGeneration
  }

  /**
   * Register one forwarded-event listener.
   * @param event - the forwarded event name.
   * @param listener - the listener invoked with the emit frame's args.
   * @returns disposer for this exact registration.
   */
  subscribe(event: string, listener: RemoteEventListener): () => void {
    let set = this.listeners.get(event)
    if (set === undefined) {
      set = new Set()
      this.listeners.set(event, set)
    }
    set.add(listener)
    return () => {
      const current = this.listeners.get(event)
      if (current === undefined) return false
      const removed = current.delete(listener)
      if (current.size === 0) this.listeners.delete(event)
      return removed
    }
  }

  /**
   * Register the waterfall answerer (the UI approval/question components).
   * One answerer at a time; a later registration replaces the earlier one.
   * Deliveries the previous answerer captured but never replied to settle
   * with the delegate outcome (`kind:'next'`) — the dsh unclaimed-waterfall
   * fall-through — so a replaced or withdrawn answerer cannot pin a slot.
   */
  setWaterfallAnswerer(answerer: WaterfallAnswerer | undefined): void {
    this.answerer = answerer
    this.settleStaleDeliveries(new Error('client api: Remote event answerer was replaced'))
  }

  /**
   * Settle every delivery the current answerer never replied to, and drop
   * them from the pending table (cancellations remove their own entry).
   */
  private settleStaleDeliveries(reason: Error): void {
    for (const [eventId, reply] of [...this.pendingDeliveries]) {
      this.pendingDeliveries.delete(eventId)
      reply({ kind: 'rejected', error: projectRemoteEventRejection(reason) })
    }
  }

  /** Withdraw the generation source and wait for active listener work to quiesce. */
  async dispose(): Promise<void> {
    // The recovery ladder holds `generationSource` and may re-invoke it after
    // this dispose: mark the client withdrawn so every later generation
    // returns immediately (the dsh `unregisterGeneration` face, which the
    // ladder-hosting app owns here).
    this.withdrawn = true
    // Stale deliveries can never reply once the answerer is gone: settle them
    // with the delegate outcome (the dsh unclaimed-waterfall fall-through).
    this.settleStaleDeliveries(new Error('client api: Remote event transport was disposed'))
    await Promise.allSettled([this.activeGeneration])
  }

  /** Track the current generation so disposal waits for listener work to stop. */
  private runGeneration: ConnectionGenerationSource = (signal, ready) => {
    if (this.withdrawn) {
      signal.addEventListener('abort', () => { /* settle on abort */ }, { once: true })
      return new Promise<void>((resolve) => {
        if (signal.aborted) resolve()
        else signal.addEventListener('abort', () => { resolve() }, { once: true })
      })
    }
    const tracked = this.pumpEvents(signal, ready).finally(() => {
      if (this.activeGeneration === tracked) this.activeGeneration = undefined
    })
    this.activeGeneration = tracked
    return tracked
  }

  /** Deliver one notification while containing listener failures. */
  private deliver(frame: RemoteEventEmitFrame): void {
    void Promise.resolve()
      .then(() => {
        const set = this.listeners.get(frame.event)
        if (set === undefined) return
        const runs: Array<Promise<unknown>> = []
        for (const listener of [...set]) {
          runs.push(Promise.resolve().then(() => listener(...frame.args)))
        }
        return Promise.all(runs)
      })
      .catch((error: unknown) => { this.reportError(frame.event, error) })
  }

  /** Run one connection generation over the forwarded-event logical stream. */
  private async pumpEvents(
    signal: AbortSignal,
    ready: (host: ConnectionHostInfo) => void,
  ): Promise<void> {
    let clientId: string | undefined
    const failed = new AbortController()
    const generationSignal = anySignal([signal, failed.signal])
    const active = new Map<string, AbortController>()
    const tasks = new Set<Promise<void>>()
    const source = this.openStream(
      REMOTE_EVENT_STREAM_ENDPOINT,
      REMOTE_EVENT_STREAM_PAYLOAD,
      generationSignal.signal,
    )
    let streamFailed = false
    let streamError: unknown
    try {
      for await (const value of source) {
        if (clientId === undefined) {
          const opening = parseRemoteEventReady(value)
          clientId = opening.clientId
          ready(opening.host)
          continue
        }
        const frame = parseRemoteEventFrame(value)
        if (frame.type === 'cancel') {
          active.get(frame.eventId)?.abort(new Error('client api: Remote event was cancelled by the host'))
          continue
        }
        if (frame.type === 'emit') {
          this.deliver(frame)
          continue
        }
        const controller = new AbortController()
        active.set(frame.eventId, controller)
        const deliverySignal = anySignal([generationSignal.signal, controller.signal])
        const task = this.answer(frame, clientId, deliverySignal.signal)
          .catch((error: unknown) => {
            if (!deliverySignal.signal.aborted) failed.abort(error)
          })
          .finally(() => {
            active.delete(frame.eventId)
            tasks.delete(task)
            // Release this composite's subscriptions: a long generation with
            // many deliveries must not pin each delivery's chain off the
            // generation signal (the dsh native AbortSignal.any is GC-reclaimed;
            // the hand-rolled composition needs the explicit release).
            deliverySignal.dispose()
          })
        tasks.add(task)
      }
    } catch (error) {
      streamFailed = true
      streamError = error
    } finally {
      for (const controller of active.values()) {
        controller.abort(new Error('client api: Remote event generation ended'))
      }
      await Promise.allSettled(tasks)
      generationSignal.dispose()
    }
    if (failed.signal.aborted) {
      throw toError(failed.signal.reason, 'client api: Remote event result delivery failed')
    }
    if (signal.aborted) return
    if (streamFailed) throw streamError
    throw transportError('client api: forwarded Remote event stream ended unexpectedly')
  }

  private async answer(
    frame: RemoteEventInvocationFrame,
    clientId: string,
    signal: AbortSignal,
  ): Promise<void> {
    let outcome: RemoteEventReplyOutcome = { kind: 'next' }
    if (this.answerer !== undefined) {
      try {
        const delivered = new Promise<RemoteEventReplyOutcome>((resolve) => {
          const delivery: WaterfallDelivery = {
            event: frame.event,
            eventId: frame.eventId,
            agentId: frame.agentId,
            request: frame.request,
            signal,
            reply: (outcome) => {
              this.pendingDeliveries.delete(frame.eventId)
              resolve(outcome)
            },
          }
          this.pendingDeliveries.set(frame.eventId, delivery.reply)
          this.answerer?.(delivery)
        })
        const raced = await Promise.race([
          delivered.then(value => ({ ok: true as const, value })),
          waitForAbort(signal).then(() => ({ ok: false as const })),
        ])
        if (!raced.ok) return
        outcome = raced.value
      } catch (error) {
        if (signal.aborted) return
        outcome = { kind: 'rejected', error: projectRemoteEventRejection(error) }
      } finally {
        this.pendingDeliveries.delete(frame.eventId)
      }
    }
    if (signal.aborted) return
    const result: RemoteEventResult = {
      clientId,
      eventId: frame.eventId,
      outcome: outcome.kind === 'result' && outcome.value === undefined
        ? { kind: 'result' }
        : outcome,
    }
    const response = await this.connection.call('/api', REMOTE_EVENT_RESULT_ENDPOINT, { args: result }, signal) as {
      ok: boolean
      error?: { message: string }
    }
    if (!response.ok) throw domainError('client/remote-event', response.error?.message ?? 'client api: Remote event result call failed')
  }

  private reportError(event: string, error: unknown): void {
    console.error(`client api: Remote event ${JSON.stringify(event)} listener threw:`, error)
  }
}

/** The `$events/result` payload (`{args:{clientId,eventId,outcome}}`). */
export interface RemoteEventResult {
  readonly clientId: string
  readonly eventId: string
  readonly outcome:
    | { readonly kind: 'next' }
    | { readonly kind: 'result', readonly value?: unknown }
    | { readonly kind: 'rejected', readonly error: RemoteEventRejection }
}

/**
 * Validate and return one generation's client identity and host facts.
 * @param value - untrusted opening item.
 */
export function parseRemoteEventReady(value: unknown): {
  readonly clientId: string
  readonly host: ConnectionHostInfo
} {
  if (!isRemoteEventRecord(value)
    || !hasExactRemoteEventKeys(value, ['type', 'clientId', 'host'])
    || value.type !== 'ready'
    || !validRemoteEventId(value.clientId)
    || !isRemoteEventRecord(value.host)
    || !hasExactRemoteEventKeys(value.host, ['home'])
    || typeof value.host.home !== 'string') {
    throw new TypeError('client api: forwarded Remote event stream did not begin with ready')
  }
  return { clientId: value.clientId, host: { home: value.host.home } }
}

/** Validate one untrusted value from the gateway-internal forwarded-event stream. */
export function parseRemoteEventFrame(value: unknown): Exclude<RemoteEventDownlinkFrame, { type: 'ready' }> {
  if (!isRemoteEventRecord(value)) invalidRemoteEventFrame()
  if (value.type === 'cancel'
    && hasExactRemoteEventKeys(value, ['type', 'eventId'])
    && validRemoteEventId(value.eventId)) {
    return { type: 'cancel', eventId: value.eventId } as RemoteEventCancellationFrame
  }
  if (value.type === 'emit'
    && hasExactRemoteEventKeys(value, ['type', 'event', 'args'])
    && validRemoteEventName(value.event)
    && Array.isArray(value.args)
    && isRemoteJsonValue(value.args)) {
    return { type: 'emit', event: value.event, args: value.args } as RemoteEventEmitFrame
  }
  if (value.type === 'waterfall'
    && hasExactRemoteEventKeys(value, ['type', 'event', 'eventId', 'agentId', 'request'])
    && validRemoteEventName(value.event)
    && validRemoteEventId(value.eventId)
    && validRemoteEventId(value.agentId)
    && isRemoteEventRecord(value.request)
    && !Object.hasOwn(value.request, 'agent')
    && !Object.hasOwn(value.request, 'signal')
    && isRemoteJsonValue(value.request)) {
    return {
      type: 'waterfall',
      event: value.event,
      eventId: value.eventId,
      agentId: value.agentId,
      request: value.request,
    } as RemoteEventInvocationFrame
  }
  invalidRemoteEventFrame()
}

function isRemoteEventRecord(value: unknown): value is Record<string, unknown> {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return false
  const prototype: unknown = Object.getPrototypeOf(value)
  return prototype === Object.prototype || prototype === null
}

function hasExactRemoteEventKeys(value: Record<string, unknown>, keys: readonly string[]): boolean {
  const ownKeys = Reflect.ownKeys(value)
  return ownKeys.length === keys.length && keys.every(key => Object.hasOwn(value, key))
}

function validRemoteEventName(value: unknown): value is string {
  return typeof value === 'string' && value.length > 0
}

function validRemoteEventId(value: unknown): value is string {
  return typeof value === 'string' && value.length > 0
}

function invalidRemoteEventFrame(): never {
  throw new TypeError('client api: invalid forwarded Remote event frame')
}

function toError(reason: unknown, message: string): Error {
  return reason instanceof Error ? reason : new Error(message, { cause: reason })
}

function waitForAbort(signal: AbortSignal): Promise<void> {
  if (signal.aborted) return Promise.resolve()
  return new Promise((resolve) => {
    signal.addEventListener('abort', () => { resolve() }, { once: true })
  })
}

/** A composed signal whose source subscriptions can be released. */
interface DisposableSignal {
  readonly signal: AbortSignal
  /** Remove this composite's listeners from its sources. */
  dispose(): void
}

/**
 * Any-of abort composition (the local stand-in for `AbortSignal.any`, es2022
 * target). Unlike the native any, the source subscriptions are pinned unless
 * `dispose()` runs: each composite removes its listeners exactly once, when
 * the delivery that owns it settles.
 */
function anySignal(signals: ReadonlyArray<AbortSignal>): DisposableSignal {
  const controller = new AbortController()
  const listeners: Array<() => void> = []
  let disposed = false
  for (const signal of signals) {
    if (signal.aborted) {
      controller.abort(signal.reason)
      return { signal: controller.signal, dispose: () => { disposed = true } }
    }
    const forward = (): void => { controller.abort(signal.reason) }
    listeners.push(() => { signal.removeEventListener('abort', forward) })
    signal.addEventListener('abort', forward, { once: true })
  }
  return {
    signal: controller.signal,
    dispose: () => {
      if (disposed) return
      disposed = true
      for (const remove of listeners) remove()
    },
  }
}

/**
 * Project an arbitrary rejection to stable, JSON-safe error fields.
 * @param reason - value thrown or rejected by a client listener.
 * @returns wire-safe rejection fields.
 */
export function projectRemoteEventRejection(reason: unknown): RemoteEventRejection {
  const record = typeof reason === 'object' && reason !== null ? reason : undefined
  const name = stringProperty(record, 'name') ?? 'Error'
  const message = stringProperty(record, 'message') ?? String(reason)
  const code = stringProperty(record, 'code')
  const details = record === undefined ? undefined : Reflect.get(record, 'details') as unknown
  return {
    name,
    message,
    ...(code === undefined ? {} : { code }),
    ...(details === undefined || !isRemoteJsonValue(details) ? {} : { details }),
  }
}

function stringProperty(record: object | undefined, key: string): string | undefined {
  if (record === undefined) return undefined
  const value: unknown = Reflect.get(record, key)
  return typeof value === 'string' ? value : undefined
}

/** Correlation id factory for a generation's client identity (host-assigned on the wire; the client echo tests use the fixture values). */
export function newEventClientId(): string {
  return randomUuid()
}
