/** The deliverables api surface (W5-e-3; appendix v3 §8.5 deliverables row,
 * PRD 19.2 item 59).
 *
 * Two data sources back the cards, and this module keeps them separate:
 *
 * - The **presented** card reads durable `deliverables/presented` events off
 *   the session timeline (`{turn, callId, files:[{path, description?}]}`);
 *   the rows are the model's declared deliveries, never a synthesized list.
 * - The **changed files** card reads the `workspace/changes` event's `turn`
 *   and then fetches `/api/changes.summary` for that turn's recorded git
 *   summary (`fr-changes` records it; the route projects five fields and
 *   strips `cwd`/`snapshot`).
 *
 * The `/api/present.open` and `/api/changes.open` routes are exact HTTP
 * routes (not the `/api` RPC envelope). fr has no native desktop opener, so
 * they answer `409 Host desktop unavailable.` by construction (PRD 19.2 item
 * 59(7)); the open affordance surfaces that refusal honestly instead of
 * fabricating a success or a preview the build cannot draw.
 */

import { transportError, validationError } from './errors.ts'
import type { SessionEventLike } from './stream.ts'

/** One declared file (the dsh `PresentedFile`). */
export interface PresentedFile {
  readonly path: string
  /** The model-supplied description, when it named one. */
  readonly description?: string
}

/** One `deliverables/presented` payload (the dsh `isPresentedData` shape). */
export interface PresentedPayload {
  readonly turn: number
  readonly callId: string
  readonly files: readonly PresentedFile[]
}

/** One changed file in a turn's summary (the `fr-changes` `ChangedFile`). */
export interface ChangedFileRow {
  readonly path: string
  readonly display: string
  readonly added: number
  readonly deleted: number
  readonly binary?: boolean
  readonly oversized?: boolean
}

/** The `/api/changes.summary` reply (the five-field projection). */
export interface ChangesSummary {
  readonly turn: number
  readonly files: readonly ChangedFileRow[]
  readonly total: number
  readonly added: number
  readonly deleted: number
}

/** One hunk of a text comparison, served by `/api/changes.diff`. */
export interface DiffHunk {
  readonly oldStart: number
  readonly oldLines: number
  readonly newStart: number
  readonly newLines: number
  readonly lines: readonly string[]
}

/** A comparison, or a reason no textual comparison can be drawn. */
export type ChangesDiff =
  | { readonly kind: 'binary'; readonly path: string; readonly display: string }
  | { readonly kind: 'oversized'; readonly path: string; readonly display: string }
  | { readonly kind: 'text'; readonly path: string; readonly display: string; readonly before: boolean; readonly after: boolean; readonly coarse: boolean; readonly hunks: readonly DiffHunk[] }

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function safeInteger(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0
}

/** Strictly validate a Host comparison; malformed and unsafe rows never render. */
export function decodeChangesDiff(value: unknown): ChangesDiff | undefined {
  if (!isRecord(value) || typeof value.path !== 'string' || value.path === '' || typeof value.display !== 'string' || value.display === '') return undefined
  const base = { path: value.path, display: value.display }
  if (value.kind === 'binary' || value.kind === 'oversized') return { kind: value.kind, ...base }
  if (value.kind !== 'text' || typeof value.before !== 'boolean' || typeof value.after !== 'boolean' || typeof value.coarse !== 'boolean' || !Array.isArray(value.hunks)) return undefined
  const hunks: DiffHunk[] = []
  for (const entry of value.hunks) {
    if (!isRecord(entry) || !safeInteger(entry.oldStart) || !safeInteger(entry.oldLines) || !safeInteger(entry.newStart) || !safeInteger(entry.newLines)
      || !Array.isArray(entry.lines) || !entry.lines.every(line => typeof line === 'string' && /^[+ -]/.test(line))) return undefined
    const oldCount = entry.lines.filter(line => !line.startsWith('-')).length
    const newCount = entry.lines.filter(line => !line.startsWith('+')).length
    if (oldCount !== entry.oldLines || newCount !== entry.newLines) return undefined
    hunks.push({ oldStart: entry.oldStart, oldLines: entry.oldLines, newStart: entry.newStart, newLines: entry.newLines, lines: entry.lines })
  }
  return { kind: 'text', ...base, before: value.before, after: value.after, coarse: value.coarse, hunks }
}

/** The comparison URL for a file's original index in the summary. */
export function changesDiffUrl(sessionId: string, seq: number, index: number): string {
  const query = new URLSearchParams({ sessionId, seq: String(seq), index: String(index) })
  return `/api/changes.diff?${query.toString()}`
}

/** Read the comparison with explicit missing and error semantics. */
export async function fetchChangesDiff(
  sessionId: string,
  seq: number,
  index: number,
  fetchImpl: (input: string, init?: { credentials?: 'include' }) => Promise<Response> = fetch,
): Promise<ChangesDiff | 'missing'> {
  const response = await fetchImpl(changesDiffUrl(sessionId, seq, index), { credentials: 'include' })
  if (response.status === 404) return 'missing'
  if (!response.ok) throw transportError(`changes.diff ${String(response.status)}`)
  const diff = decodeChangesDiff(await response.json())
  if (diff === undefined) throw validationError('changes.diff: malformed body')
  return diff
}

/** One delivered row carrying its announcing event's sequence (the dsh
 * `PresentedPath`: the coordinates the open route needs). */export interface PresentedRow extends PresentedFile {
  readonly seq: number
  /** The original index inside the event's `files` array. */
  readonly index: number
}

/** The deliverables one turn accumulated, keyed by turn ordinal. */
export interface TurnDeliverables {
  readonly turn: number
  /** Declared files in first-seen path order (deduplicated). */
  readonly presented: readonly PresentedRow[]
  /** The turn's `workspace/changes` announcing sequence, when present. */
  readonly changesSeq?: number
}

/** The payload of one wire event (its `data` member). */
function payloadOf(event: SessionEventLike): Record<string, unknown> {
  const data = event.data
  return typeof data === 'object' && data !== null && !Array.isArray(data)
    ? data as Record<string, unknown>
    : {}
}

/** Decode one `deliverables/presented` payload (the dsh `isPresentedData` +
 * `isPresentedFile` guards: a malformed event yields no rows). */
export function presentedPayloadOf(event: SessionEventLike): PresentedPayload | undefined {
  if (event.type !== 'deliverables/presented') return undefined
  const payload = payloadOf(event)
  const turn = payload.turn
  const callId = payload.callId
  const files = payload.files
  if (typeof turn !== 'number' || !Number.isSafeInteger(turn) || turn < 1) return undefined
  if (typeof callId !== 'string' || callId === '') return undefined
  if (!Array.isArray(files)) return undefined
  const decoded: PresentedFile[] = []
  for (const file of files) {
    if (typeof file !== 'object' || file === null || Array.isArray(file)) continue
    const record = file as Record<string, unknown>
    const path = record.path
    if (typeof path !== 'string' || path.trim() === '') continue
    const description = record.description
    if (description !== undefined && typeof description !== 'string') continue
    decoded.push(description === undefined ? { path } : { path, description })
  }
  return { turn, callId, files: decoded }
}

/** The `turn` a `workspace/changes` event announces (the dsh
 * `isChangesEvent` guard), or `undefined` for any other event. */
export function changesTurnOf(event: SessionEventLike): number | undefined {
  if (event.type !== 'workspace/changes') return undefined
  const turn = payloadOf(event).turn
  return typeof turn === 'number' && Number.isSafeInteger(turn) && turn >= 1 ? turn : undefined
}

/** Group one timeline's deliverables events by turn (the dsh
 * `deliverablesDefinition` fold). Turns appear in first-seen order; a file
 * declared twice in one turn keeps its first declaration (the dsh
 * `presentedForClosing` dedupe by path). */
export function turnDeliverablesOf(events: readonly SessionEventLike[]): readonly TurnDeliverables[] {
  const order: number[] = []
  const turns = new Map<number, { presented: PresentedRow[], seen: Set<string>, changesSeq?: number }>()
  for (const event of events) {
    const presented = presentedPayloadOf(event)
    if (presented !== undefined) {
      let bucket = turns.get(presented.turn)
      if (bucket === undefined) {
        bucket = { presented: [], seen: new Set<string>() }
        turns.set(presented.turn, bucket)
        order.push(presented.turn)
      }
      presented.files.forEach((file, index) => {
        if (bucket.seen.has(file.path)) return
        bucket.seen.add(file.path)
        bucket.presented.push({ ...file, seq: event.seq, index })
      })
      continue
    }
    const turn = changesTurnOf(event)
    if (turn !== undefined) {
      let bucket = turns.get(turn)
      if (bucket === undefined) {
        bucket = { presented: [], seen: new Set<string>() }
        turns.set(turn, bucket)
        order.push(turn)
      }
      bucket.changesSeq = event.seq
    }
  }
  return order.map((turn) => {
    const bucket = turns.get(turn)
    if (bucket === undefined) return { turn, presented: [] }
    return {
      turn,
      presented: bucket.presented,
      ...bucket.changesSeq === undefined ? {} : { changesSeq: bucket.changesSeq },
    }
  })
}

/** Validate one `/api/changes.summary` document (the dsh `isChangesSummary`
 * guard: a malformed body is never rendered as a summary). */
export function decodeChangesSummary(value: unknown): ChangesSummary | undefined {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return undefined
  const record = value as Record<string, unknown>
  const { turn, files, total, added, deleted } = record
  if (typeof turn !== 'number' || !Number.isSafeInteger(turn)) return undefined
  if (typeof total !== 'number' || typeof added !== 'number' || typeof deleted !== 'number') return undefined
  if (!Array.isArray(files)) return undefined
  const rows: ChangedFileRow[] = []
  for (const file of files) {
    if (typeof file !== 'object' || file === null || Array.isArray(file)) return undefined
    const row = file as Record<string, unknown>
    if (typeof row.path !== 'string' || typeof row.display !== 'string') return undefined
    if (typeof row.added !== 'number' || typeof row.deleted !== 'number') return undefined
    rows.push({
      path: row.path,
      display: row.display,
      added: row.added,
      deleted: row.deleted,
      ...row.binary === true ? { binary: true } : {},
      ...row.oversized === true ? { oversized: true } : {},
    })
  }
  return { turn, files: rows, total, added, deleted }
}

/** The URL one changed-files summary is read from (the dsh
 * `changesSummaryUrl`). */
export function changesSummaryUrl(sessionId: string, seq: number): string {
  const query = new URLSearchParams({ sessionId, seq: String(seq) })
  return `/api/changes.summary?${query.toString()}`
}

/** The URL one declared file's open action posts to (the dsh
 * `presentedFileUrl`). */
export function presentedFileUrl(sessionId: string, seq: number, index: number): string {
  const query = new URLSearchParams({ sessionId, seq: String(seq), index: String(index) })
  return `/api/present.open?${query.toString()}`
}

/** Read one turn's changed-files summary (`204`/`404` is a definite
 * "unavailable" — fr answers 204 for a missing in-memory summary so old
 * `workspace/changes` events do not log a console 404; a non-OK body raises;
 * a malformed body is `undefined` rather than a fabricated summary). */
export async function fetchChangesSummary(
  sessionId: string,
  seq: number,
  fetchImpl: (input: string, init?: { credentials?: 'include' }) => Promise<Response> = fetch,
): Promise<ChangesSummary | 'missing'> {
  const response = await fetchImpl(changesSummaryUrl(sessionId, seq), { credentials: 'include' })
  if (response.status === 204 || response.status === 404) return 'missing'
  if (!response.ok) throw transportError(`changes.summary ${String(response.status)}`)
  const summary = decodeChangesSummary(await response.json())
  if (summary === undefined) throw validationError('changes.summary: malformed body')
  return summary
}

/** One open attempt's outcome: the route's own refusal text, or `opened`
 * for a 2xx (structurally unreachable in fr — no native opener). */
export type OpenOutcome =
  | { readonly kind: 'opened' }
  | { readonly kind: 'refused', readonly status: number, readonly text: string }
  | { readonly kind: 'failed', readonly reason: string }

/** Request one declared file's open (`/api/present.open`). The absent
 * desktop is a `409`; this returns the route's text verbatim so the surface
 * reports it instead of implying an open happened. */
export async function requestPresentedOpen(
  sessionId: string,
  seq: number,
  index: number,
  fetchImpl: (input: string, init?: { credentials?: 'include' | 'same-origin', method?: string }) => Promise<Response> = fetch,
): Promise<OpenOutcome> {
  let response: Response
  try {
    response = await fetchImpl(presentedFileUrl(sessionId, seq, index), {
      credentials: 'same-origin',
      method: 'POST',
    })
  } catch (error) {
    return { kind: 'failed', reason: error instanceof Error ? error.message : String(error) }
  }
  const text = await response.text().catch(() => '')
  if (response.ok) return { kind: 'opened' }
  return { kind: 'refused', status: response.status, text: text === '' ? `HTTP ${String(response.status)}` : text }
}
