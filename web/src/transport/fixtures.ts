/** Typed loaders for the shared protocol fact anchors in `web/test-fixtures/`. */

import recoveryLadderJson from '../../test-fixtures/recovery-ladder.json'
import muxFramesJson from '../../test-fixtures/mux-frames.json'
import eventsFramesJson from '../../test-fixtures/events-frames.json'
import unaryEnvelopeJson from '../../test-fixtures/unary-envelope.json'

/** Recovery-timing defaults plus the pinned cap table both test faces read. */
export interface RecoveryLadderFixture {
  readonly defaults: {
    readonly backoffBaseMs: number
    readonly backoffFactor: number
    readonly backoffMaxMs: number
    readonly generationReadyWarnMs: number
    readonly generationReadyTimeoutMs: number
  }
  readonly caps: ReadonlyArray<{ readonly attempt: number, readonly capMs: number }>
  readonly jitter: { readonly rule: string, readonly minFractionOfCap: number, readonly maxFractionOfCap: number }
  readonly semantics: {
    readonly warnCancelsGeneration: boolean
    readonly timeoutAbortsGeneration: boolean
    readonly readyResetsAttempt: boolean
    readonly manualReconnectResetsAttempt: boolean
    readonly sourceSettleStartsNextAttempt: boolean
    readonly sinkExceptionKillsLoop: boolean
  }
  readonly maxTimerMs: number
}

/** Mux frame samples shared by the Rust pin test and the vitest behavior test. */
export interface MuxFramesFixture {
  readonly path: string
  readonly streamId: string
  readonly clientFrames: {
    readonly open: Record<string, unknown>
    readonly item: Record<string, unknown>
    readonly itemNoValue: Record<string, unknown>
    readonly end: Record<string, unknown>
    readonly cancel: Record<string, unknown>
  }
  readonly serverFrames: {
    readonly item: Record<string, unknown>
    readonly itemNoValue: Record<string, unknown>
    readonly error: Record<string, unknown>
    readonly end: Record<string, unknown>
  }
  readonly invalidServerFrames: Record<string, Record<string, unknown> | string>
  readonly closeCodes: {
    readonly binaryFrame: { readonly code: number, readonly reason: string, readonly side: string }
    readonly malformedFrame: { readonly code: number, readonly reason: string, readonly side: string }
    readonly clientInvalidFrame: { readonly code: number, readonly reason: string, readonly side: string }
  }
}

/** `$events` downlink frame samples plus the three outcome wire shapes. */
export interface EventsFramesFixture {
  readonly streamEndpoint: string
  readonly streamPayload: { readonly args: Record<string, never> }
  readonly resultEndpoint: string
  readonly ready: {
    readonly valid: Record<string, unknown>
    readonly invalid: Record<string, Record<string, unknown>>
  }
  readonly emit: { readonly valid: Record<string, unknown>, readonly invalid: Record<string, Record<string, unknown>> }
  readonly waterfall: { readonly valid: Record<string, unknown>, readonly invalid: Record<string, Record<string, unknown>> }
  readonly cancel: { readonly valid: Record<string, unknown>, readonly invalid: Record<string, Record<string, unknown>> }
  readonly outcomeShapes: {
    readonly next: Record<string, unknown>
    readonly resultWithValue: Record<string, unknown>
    readonly resultBare: Record<string, unknown>
    readonly rejected: Record<string, unknown>
  }
}

/** Unary RPC envelope samples plus the route slicing rule examples. */
export interface UnaryEnvelopeFixture {
  readonly channel: string
  readonly channelPattern: string
  readonly endpointSegmentPattern: string
  readonly contentType: string
  readonly request: Record<string, unknown>
  readonly routeExamples: ReadonlyArray<{ readonly channel: string, readonly endpoint: string, readonly route: string }>
  readonly responseOk: Record<string, unknown>
  readonly responseError: Record<string, unknown>
  readonly invalidResponses: Record<string, Record<string, unknown>>
  readonly invalidTargets: Record<string, string>
  readonly transportFailureMessage: string
  readonly rpcIdMismatchMessage: string
}

const recoveryLadder = recoveryLadderJson as unknown as RecoveryLadderFixture
const muxFrames = muxFramesJson as unknown as MuxFramesFixture
const eventsFrames = eventsFramesJson as unknown as EventsFramesFixture
const unaryEnvelope = unaryEnvelopeJson as unknown as UnaryEnvelopeFixture

/** The recovery-ladder fact anchor (defaults, cap table, jitter, semantics). */
export function loadRecoveryLadder(): RecoveryLadderFixture {
  return recoveryLadder
}

/** The mux frame fact anchor. */
export function loadMuxFrames(): MuxFramesFixture {
  return muxFrames
}

/** The `$events` frame fact anchor. */
export function loadEventsFrames(): EventsFramesFixture {
  return eventsFrames
}

/** The unary envelope fact anchor. */
export function loadUnaryEnvelope(): UnaryEnvelopeFixture {
  return unaryEnvelope
}
