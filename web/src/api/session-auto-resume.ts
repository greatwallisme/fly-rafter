/** The optional Session auto-resume face (dsh 0.4 `sessionAutoResume`
 * Remote namespace): the whole-view `watch` stream and the `decide` unary. */

import { callApi } from './rpc.ts'
import { validationError } from './errors.ts'
import type { RpcCaller } from '../transport/rpc.ts'
import type { RemoteStreamMuxClient } from '../transport/index.ts'

/** How the previous Host process ended. */
export type SessionAutoResumePreviousRun = 'settled' | 'unsettled'

/** Progress of one startup candidate. */
export type SessionAutoResumeStatus =
  | 'awaiting-decision'
  | 'queued'
  | 'resuming'
  | 'resumed'
  | 'failed'

/** One startup candidate of this Host run. */
export interface SessionAutoResumeItem {
  readonly sessionId: string
  readonly title?: string
  readonly status: SessionAutoResumeStatus
  readonly error?: string
  readonly errorCode?: string
}

/** One settled candidate kept in a run report. */
export interface SessionAutoResumeReportItem {
  readonly sessionId: string
  readonly title?: string
  readonly status: 'resumed' | 'failed'
  readonly error?: string
  readonly errorCode?: string
}

/** The report of an earlier Host run the user has not closed. */
export interface SessionAutoResumeEarlierRun {
  readonly runId: string
  readonly startedAt: number
  readonly items: readonly SessionAutoResumeReportItem[]
}

/** One whole frame of the `watch` stream. */
export interface SessionAutoResumeView {
  readonly previousRun: SessionAutoResumePreviousRun
  readonly selectionLimit: number
  readonly items: readonly SessionAutoResumeItem[]
  readonly earlierRuns: readonly SessionAutoResumeEarlierRun[]
}

/** One user decision. */
export interface SessionAutoResumeDecision {
  readonly resume: readonly string[]
  readonly dismiss: readonly string[]
  readonly acknowledge?: readonly string[]
}

const STATUSES: ReadonlySet<string> = new Set([
  'awaiting-decision', 'queued', 'resuming', 'resumed', 'failed',
])

function assertFields(value: unknown, label: string): asserts value is Record<string, unknown> {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) {
    throw validationError(`session auto-resume: invalid ${label}`)
  }
}

function assertOptionalString(object: Record<string, unknown>, field: string, label: string): void {
  const value = object[field]
  if (value !== undefined && typeof value !== 'string') {
    throw validationError(`session auto-resume: invalid ${label}.${field}`)
  }
}

function parseItem(value: unknown, report: boolean): SessionAutoResumeItem | SessionAutoResumeReportItem {
  assertFields(value, 'item')
  const label = report ? 'reportItem' : 'item'
  if (typeof value.sessionId !== 'string' || value.sessionId.length === 0) {
    throw validationError(`session auto-resume: invalid ${label}.sessionId`)
  }
  if (typeof value.status !== 'string' || !STATUSES.has(value.status)) {
    throw validationError(`session auto-resume: invalid ${label}.status`)
  }
  if (report && value.status !== 'resumed' && value.status !== 'failed') {
    throw validationError(`session auto-resume: invalid ${label}.status`)
  }
  assertOptionalString(value, 'title', label)
  assertOptionalString(value, 'error', label)
  assertOptionalString(value, 'errorCode', label)
  return value as unknown as SessionAutoResumeItem | SessionAutoResumeReportItem
}

/** Validates one `watch` frame (the recovery view document). */
export function parseSessionAutoResumeView(value: unknown): SessionAutoResumeView {
  assertFields(value, 'view')
  if (value.previousRun !== 'settled' && value.previousRun !== 'unsettled') {
    throw validationError('session auto-resume: invalid previousRun')
  }
  if (typeof value.selectionLimit !== 'number' || !Number.isInteger(value.selectionLimit) || value.selectionLimit < 0) {
    throw validationError('session auto-resume: invalid selectionLimit')
  }
  if (!Array.isArray(value.items) || !Array.isArray(value.earlierRuns)) {
    throw validationError('session auto-resume: invalid view lists')
  }
  const items = value.items.map(item => parseItem(item, false)) as SessionAutoResumeItem[]
  const earlierRuns = value.earlierRuns.map((run) => {
    assertFields(run, 'earlierRun')
    if (typeof run.runId !== 'string' || run.runId.length === 0) {
      throw validationError('session auto-resume: invalid earlierRun.runId')
    }
    if (typeof run.startedAt !== 'number' || !Number.isFinite(run.startedAt)) {
      throw validationError('session auto-resume: invalid earlierRun.startedAt')
    }
    if (!Array.isArray(run.items)) {
      throw validationError('session auto-resume: invalid earlierRun.items')
    }
    return {
      runId: run.runId,
      startedAt: run.startedAt,
      items: run.items.map(item => parseItem(item, true)) as SessionAutoResumeReportItem[],
    }
  })
  return {
    previousRun: value.previousRun,
    selectionLimit: value.selectionLimit,
    items,
    earlierRuns,
  }
}

/** Applies one user decision; the next view frame shows its effect. */
export async function sessionAutoResumeDecide(
  rpc: RpcCaller,
  decision: SessionAutoResumeDecision,
  signal?: AbortSignal,
): Promise<void> {
  await callApi<unknown>(rpc, 'sessionAutoResume/decide', { decision }, signal)
}

/** The session auto-resume face the web client composes. */
export interface SessionAutoResumeApi {
  decide(decision: SessionAutoResumeDecision, signal?: AbortSignal): Promise<void>
  watch(signal: AbortSignal): AsyncGenerator<SessionAutoResumeView, void, void>
}

/** Composes the decision unary and the mux watch stream. */
export function createSessionAutoResumeApi(
  rpc: RpcCaller,
  mux: RemoteStreamMuxClient,
): SessionAutoResumeApi {
  return {
    decide: (decision, signal) => sessionAutoResumeDecide(rpc, decision, signal),
    async *watch(signal) {
      for await (const value of mux.open('sessionAutoResume/watch', { args: {} }, signal)) {
        yield parseSessionAutoResumeView(value)
      }
    },
  }
}
