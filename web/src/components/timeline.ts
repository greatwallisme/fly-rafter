/** Timeline derivation (LEDGER E: the 15 conversation node kinds).
 *
 * dsh derives its transcript from a per-node lifecycle projection: a Definition
 * collapses several durable events into one logical row (`step/start` + streamed
 * chunks + `assistant/message` -> one assistant step; `command/run` +
 * `command/done` -> one command card; `turn/start` + `turn/end` -> the
 * turn-process disclosure + turn tail). fr receives the flat event log, so this
 * module reproduces the same *presentation* projection from that log:
 *
 * - user vs steering vs turn-trigger is decided from the `agent/inbox/spliced`
 *   claims (a human message claimed for a running step is steering; a
 *   non-human message claimed to wake a turn is a trigger notice; any other
 *   non-human injection is context).
 * - assistant text/reasoning/image blocks come from `assistant/message`
 *   (`message.content`), and a still-running step renders from the live
 *   `assistant-stream` frames until its settled message replaces it.
 * - turn error / max-tokens / process / tail come from each turn's
 *   `turn/start`..`turn/end` bounds.
 *
 * The output is one flat, ordered row list. Each row names its turn and how
 * whole-turn folding treats it (`controller` = the duration disclosure,
 * `process` = work folded away when the turn is collapsed, `none` = always
 * visible); the renderer owns the per-turn open/closed state.
 */

import type { AssistantStreamFrame, SessionEventLike } from '../api/stream.ts'
import { blocksOf, type AssistantBlock } from './AssistantMarkdown.tsx'
import type { ContentBlock, ToolCallBlock } from './ui-primitives/dsh-deps.ts'

/** The token-usage totals the assistant action row shows. */
export interface UsageTotals {
  readonly uncachedInputTokens: number
  readonly totalTokens: number
  readonly outputTokens: number
  readonly cacheReadTokens?: number
  readonly cacheWriteTokens?: number
  readonly reasoningTokens?: number
}

/** One ordered transcript row (discriminated by `kind`). */
export type TimelineNode =
  | { readonly kind: 'user'; readonly key: string; readonly seq: number; readonly time: number; readonly text: string }
  | { readonly kind: 'steering'; readonly key: string; readonly seq: number; readonly time: number; readonly text: string }
  | {
    readonly kind: 'context'; readonly key: string; readonly seq: number; readonly time: number
    readonly content: readonly unknown[]; readonly source: Readonly<Record<string, unknown>>
  }
  | {
    readonly kind: 'turn-trigger'; readonly key: string; readonly seq: number; readonly time: number
    readonly source: Readonly<Record<string, unknown>>; readonly content: readonly unknown[]
  }
  | {
    readonly kind: 'system-prompt'; readonly key: string; readonly seq: number; readonly time: number
    readonly text: string; readonly update: boolean
  }
  | {
    readonly kind: 'assistant-step'; readonly key: string; readonly seq: number; readonly time: number
    readonly turn: number | undefined; readonly blocks: readonly AssistantBlock[]
    readonly streaming: boolean; readonly messageId: string | undefined; readonly usage: UsageTotals | undefined
  }
  | {
    readonly kind: 'tool'; readonly key: string; readonly seq: number; readonly time: number
    readonly turn: number | undefined; readonly name: string; readonly summary: string
    /** The assembled call (arguments + result + PTC children) the card renders. */
    readonly block: ToolCallBlock
  }
  | {
    readonly kind: 'command'; readonly key: string; readonly seq: number; readonly time: number
    readonly turn: number | undefined; readonly name: string; readonly args: string; readonly outcome: string | undefined
  }
  | {
    readonly kind: 'manual-compaction'; readonly key: string; readonly seq: number; readonly time: number
    readonly turn: number | undefined; readonly summary: string | null
  }
  | {
    readonly kind: 'compaction'; readonly key: string; readonly seq: number; readonly time: number
    readonly turn: number | undefined; readonly summary: string | null
    readonly shadowedItemCount: number | null; readonly shadowedTokenCount: number | null
  }
  | {
    readonly kind: 'model-retry'; readonly key: string; readonly seq: number; readonly time: number
    readonly turn: number | undefined; readonly retryState: 'scheduled' | 'started' | 'cancelled'
    readonly retry: number; readonly maximum: number | '∞'; readonly delayMs: number; readonly failure: string
  }
  | {
    readonly kind: 'turn-error'; readonly key: string; readonly seq: number; readonly time: number
    readonly turn: number; readonly code: string | undefined; readonly message: string; readonly stopped: boolean
  }
  | { readonly kind: 'turn-max-tokens'; readonly key: string; readonly seq: number; readonly time: number; readonly turn: number }
  | {
    readonly kind: 'turn-process'; readonly key: string; readonly seq: number; readonly time: number
    readonly turn: number; readonly elapsedMs: number | undefined; readonly stopped: boolean; readonly failed: boolean
    /** Whether the turn has process content a collapse action can hide. */
    readonly collapseable: boolean
  }
  | {
    readonly kind: 'turn-tail'; readonly key: string; readonly seq: number; readonly time: number
    readonly turn: number; readonly endSeq: number; readonly actionText: string; readonly usage: UsageTotals | undefined
  }
  | {
    readonly kind: 'unknown'; readonly key: string; readonly seq: number; readonly time: number
    readonly typeName: string; readonly payload: unknown
  }

/** How whole-turn folding treats one row. */
export type FoldRole = 'none' | 'controller' | 'process'

/** One rendered row plus its turn-folding metadata. */
export interface TimelineRow {
  readonly node: TimelineNode
  /** The turn this row belongs to (the folding key); `undefined` outside a turn. */
  readonly turn: number | undefined
  readonly fold: FoldRole
}

/** A row under construction with its explicit ordering key. */
interface Staged {
  readonly row: TimelineRow
  readonly sortSeq: number
  /** Secondary order at equal `sortSeq` (controller first, then content, tail last). */
  readonly order: number
}

/** One in-progress tool call assembled from `tool/call`, its PTC children, and
 * (once settled) its `tool/result`, keyed by callId. */
interface ToolAccumulator {
  callId: string
  parentCallId: string | undefined
  name: string
  turn: number | undefined
  time: number
  seq: number
  arguments: string
  step: number | undefined
  children: ToolAccumulator[]
  result: Record<string, unknown> | undefined
}

/** Readers over one call's argument JSON (the dsh `PartialArguments` subset). */
function argsOf(raw: string): ToolArgsView {
  let value: unknown
  try {
    value = JSON.parse(raw)
  } catch {
    value = undefined
  }
  const record = typeof value === 'object' && value !== null && !Array.isArray(value)
    ? value as Readonly<Record<string, unknown>> : undefined
  const text = (key: string): string | undefined => {
    const field = record?.[key]
    return typeof field === 'string' ? field : undefined
  }
  return {
    has: (key) => record !== undefined && Object.hasOwn(record, key),
    complete: (key) => record !== undefined && Object.hasOwn(record, key),
    text,
    stringLength: (key, options) => {
      const value = text(key)
      if (value === undefined) return undefined
      const step = options?.step ?? 1
      const offset = options?.offset ?? 0
      return step <= 1 ? value.length : offset + Math.ceil((value.length - offset) / step) * step
    },
  }
}

/** A call's argument view type (mirrors the tool layer's ToolArgs). */
interface ToolArgsView {
  has(key: string): boolean
  complete(key: string): boolean
  text(key: string): string | undefined
  stringLength(key: string, options?: { readonly step?: number; readonly offset?: number }): number | undefined
}

/** Serialize a call's `arguments` field to text: a string is kept, a JSON object
 * (the PTC dispatch shape) is stringified, anything else is empty. */
function argsRawOf(value: unknown): string {
  if (typeof value === 'string') return value
  if (typeof value === 'object' && value !== null) {
    try { return JSON.stringify(value) } catch { return '' }
  }
  return ''
}

/** Whether `callId` appears anywhere in one accumulator's subtree. */
function containsCall(acc: ToolAccumulator, callId: string): boolean {
  if (acc.callId === callId) return true
  return acc.children.some((child) => containsCall(child, callId))
}

/** Find a call accumulator by id, walking nested PTC children (dispatch parent
 * may itself be a subcall at depth > 1). */
function findCall(calls: ReadonlyMap<string, ToolAccumulator>, callId: string): ToolAccumulator | undefined {
  const direct = calls.get(callId)
  if (direct !== undefined) return direct
  const walk = (items: readonly ToolAccumulator[]): ToolAccumulator | undefined => {
    for (const item of items) {
      if (item.callId === callId) return item
      const nested = walk(item.children)
      if (nested !== undefined) return nested
    }
    return undefined
  }
  for (const root of calls.values()) {
    const found = walk(root.children)
    if (found !== undefined) return found
  }
  return undefined
}

/** Finalize one accumulated call (and its children) into a {@link ToolCallBlock}.
 * `parentCallId` is carried on both stages so a settled subcall keeps the nested
 * presentation; the structured error is read from the result's top-level `error`
 * (the dsh `tool/result` sibling of `message`), never from inside `message`. */
function finalizeCall(acc: ToolAccumulator): ToolCallBlock {
  const children = acc.children.map(finalizeCall)
  const raw = acc.arguments
  const args = argsOf(raw)
  const base = {
    callId: acc.callId,
    name: acc.name,
    turn: acc.turn ?? 0,
    step: acc.step ?? 0,
    time: acc.time,
    args,
    subCalls: children,
    ...(acc.parentCallId === undefined ? {} : { parentCallId: acc.parentCallId }),
  }
  if (acc.result === undefined) {
    return { ...base, phase: 'start', argsRaw: raw }
  }
  const message = asRecord(acc.result.message)
  const errorValue = acc.result.error
  const error = typeof errorValue === 'object' && errorValue !== null && !Array.isArray(errorValue)
    && typeof (errorValue as Record<string, unknown>).name === 'string'
    && typeof (errorValue as Record<string, unknown>).code === 'string'
    ? errorValue as { name: string, code: string, reason?: string } : undefined
  return {
    kind: 'tool-result',
    ...base,
    seq: num(acc.result.seq) ?? acc.seq,
    time: num(acc.result.time) ?? acc.time,
    call: { name: acc.name, argsRaw: raw },
    callTime: acc.time,
    content: (Array.isArray(message.content) ? message.content : []) as readonly ContentBlock[],
    isError: message.isError === true,
    ...(error === undefined ? {} : { error }),
    ...(acc.result.meta === undefined ? {} : { meta: acc.result.meta }),
  }
}

/** The payload object of one wire event (the `data` member). */
export function payloadOf(event: SessionEventLike): Record<string, unknown> {
  const data = event.data
  return typeof data === 'object' && data !== null && !Array.isArray(data)
    ? data as Record<string, unknown>
    : {}
}

function asRecord(value: unknown): Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
    ? value as Record<string, unknown>
    : {}
}

function str(value: unknown): string | undefined {
  return typeof value === 'string' ? value : undefined
}

function num(value: unknown): number | undefined {
  return typeof value === 'number' && Number.isFinite(value) ? value : undefined
}

/** A non-negative safe-integer turn ordinal, if present. */
function turnValue(payload: Record<string, unknown>): number | undefined {
  const turn = payload.turn
  return typeof turn === 'number' && Number.isSafeInteger(turn) && turn > 0 ? turn : undefined
}

/** Join the text parts of one content array. */
function textOfContent(content: unknown): string {
  if (!Array.isArray(content)) return ''
  return content.map((block) => {
    const record = asRecord(block)
    return record.type === 'text' && typeof record.text === 'string' ? record.text : ''
  }).join('')
}

/** The claim state one inbox splice leaves for later message classification. */
interface InboxState {
  /** The pending `next-step` queue (human messages awaited for a running step). */
  readonly stepPending: readonly string[]
  /** The pending `next-turn` queue (messages awaited to wake a new turn). */
  readonly turnPending: readonly string[]
  /** Human messages claimed by a `next-step` splice (these become steering). */
  readonly stepClaimed: ReadonlySet<string>
  /** Messages claimed by a `next-turn` splice (a non-human one wakes a trigger). */
  readonly turnClaimed: ReadonlySet<string>
}

const EMPTY_INBOX: InboxState = {
  stepPending: [], turnPending: [], stepClaimed: new Set(), turnClaimed: new Set(),
}

/** The message ids a splice batch carries (each inbox message has an `id`). */
function identitiesOf(value: unknown): string[] {
  if (!Array.isArray(value)) return []
  const out: string[] = []
  for (const raw of value) {
    const id = str(asRecord(raw).id)
    if (id !== undefined) out.push(id)
  }
  return out
}

/** Apply one `agent/inbox/spliced` payload onto the prior claim state (the dsh
 * `applySplice`): the removed batch becomes the claim for its target — a human
 * claimed from `next-step` is steering; a non-human claimed from `next-turn`
 * wakes a trigger. Each target keeps its own pending queue, so a next-turn
 * opening prompt is never mistaken for steering. */
function applySplice(previous: InboxState, payload: Record<string, unknown>): InboxState {
  const start = num(payload.start) ?? 0
  const removedCount = num(payload.removedCount) ?? 0
  const canceled = payload.outcome === 'canceled'
  const inserted = identitiesOf(payload.inserted)
  const isStep = str(payload.target) === 'next-step'
  const pending = [...(isStep ? previous.stepPending : previous.turnPending)]
  // The removed ids (the claim) come from the pending queue, not the payload's
  // inserted list (a removal carries the re-added items, usually empty).
  const removed = removedCount > 0 ? pending.splice(start, removedCount, ...inserted) : pending.splice(start, 0, ...inserted)
  const nextPending = pending
  const claimed = canceled ? (isStep ? previous.stepClaimed : previous.turnClaimed) : new Set(removed)
  if (isStep) {
    return { ...previous, stepPending: nextPending, stepClaimed: claimed }
  }
  return { ...previous, turnPending: nextPending, turnClaimed: claimed }
}

/** The system-prompt text of one `system/message` payload. */
function systemTextOf(payload: Record<string, unknown>): string {
  return textOfContent(asRecord(payload.message).content)
}

/** The token-usage totals of one usage object. The snapshot projection
 * (`tokenUsage`, dsh `TurnTokenUsage`) carries `uncachedInputTokens` +
 * `totalTokens` + optional cache buckets; an inline assistant/message `usage`
 * (raw `TokenUsage`) carries `inputTokens` + `outputTokens`. Both are accepted. */
function usageOf(payload: Record<string, unknown>): UsageTotals | undefined {
  const usage = asRecord(payload.usage)
  const input = num(usage.uncachedInputTokens) ?? num(usage.inputTokens)
  const output = num(usage.outputTokens)
  if (input === undefined && output === undefined) return undefined
  const uncachedInputTokens = input ?? 0
  const outputTokens = output ?? 0
  const cacheRead = num(usage.cacheReadTokens)
  const cacheWrite = num(usage.cacheWriteTokens)
  const reasoning = num(usage.reasoningTokens)
  // The projection's exact total is authoritative; the inline form has none, so
  // fall back to input + output + cache reads/writes (the dsh ceil-cache shape).
  const projectedTotal = num(usage.totalTokens)
  const totalTokens = projectedTotal ?? (uncachedInputTokens + outputTokens
    + (cacheRead ?? 0) + (cacheWrite ?? 0))
  return {
    uncachedInputTokens,
    outputTokens,
    totalTokens,
    ...cacheRead === undefined ? {} : { cacheReadTokens: cacheRead },
    ...cacheWrite === undefined ? {} : { cacheWriteTokens: cacheWrite },
    ...reasoning === undefined ? {} : { reasoningTokens: reasoning },
  }
}

/** Sum two usage totals (the dsh `aggregateAttempts` for the turn pill). A
 * bucket that either side lacks is dropped (it is then not "complete"). */
function addUsage(a: UsageTotals, b: UsageTotals): UsageTotals {
  const sum = (x: number | undefined, y: number | undefined): number | undefined =>
    x === undefined || y === undefined ? undefined : x + y
  const cacheRead = sum(a.cacheReadTokens, b.cacheReadTokens)
  const cacheWrite = sum(a.cacheWriteTokens, b.cacheWriteTokens)
  const reasoning = sum(a.reasoningTokens, b.reasoningTokens)
  return {
    uncachedInputTokens: a.uncachedInputTokens + b.uncachedInputTokens,
    outputTokens: a.outputTokens + b.outputTokens,
    totalTokens: a.totalTokens + b.totalTokens,
    ...cacheRead === undefined ? {} : { cacheReadTokens: cacheRead },
    ...cacheWrite === undefined ? {} : { cacheWriteTokens: cacheWrite },
    ...reasoning === undefined ? {} : { reasoningTokens: reasoning },
  }
}

/** The failure a turn-end reason carries when it is a terminal error row (the
 * dsh `endFailure`): a structured error, a signed-out cancellation, or a
 * restart-interrupted close. Ordinary user/parent aborts render no error row. */
function endFailure(reason: unknown): { message: string; code?: string; stopped: boolean } | undefined {
  const record = asRecord(reason)
  const kind = str(record.kind)
  if (kind === 'error') {
    const failure = asRecord(record.error)
    return { message: str(failure.message) ?? '', ...str(failure.code) === undefined ? {} : { code: str(failure.code) as string }, stopped: false }
  }
  if (kind === 'aborted') {
    const cause = asRecord(record.reason)
    if (str(cause.kind) === 'hook' && str(cause.reason) === 'deepseek-account/signed-out') {
      return { message: '', code: 'ACCOUNT_SIGNED_OUT', stopped: true }
    }
    return undefined
  }
  if (kind === 'interrupted') return { message: '', code: 'INTERRUPTED', stopped: true }
  return undefined
}

/** The compaction facts of one `compaction/summary` payload. The caller enters
 * only for that event type; the data carries no nested `type` tag. */
function compactionOf(payload: Record<string, unknown>): {
  summary: string | null
  manual: boolean
  shadowedItemCount: number | null
  shadowedTokenCount: number | null
} {
  const summaryBlocks = payload.summary
  let summary: string | null = null
  if (Array.isArray(summaryBlocks)) {
    const text = textOfContent(summaryBlocks)
    summary = text.trim() === '' ? null : text
  }
  return {
    summary,
    manual: str(payload.sourceCommandId) !== undefined,
    shadowedItemCount: Array.isArray(payload.shadowedSeqs) ? payload.shadowedSeqs.length : null,
    shadowedTokenCount: num(payload.shadowedTokenCount) ?? null,
  }
}

/** The retry-chain facts of one `llm/retry` or `llm/retry-started` event. */
interface RetryFacts {
  readonly retryId: string
  readonly retry: number
  readonly maximum: number | '∞'
  readonly delayMs: number
  readonly failure: string
  readonly started: boolean
}

function retryOf(event: SessionEventLike): RetryFacts | undefined {
  const payload = payloadOf(event)
  const retryId = str(payload.retryId)
  if (retryId === undefined || retryId === '') return undefined
  const maxRetries = num(payload.maxRetries)
  return {
    retryId,
    retry: num(payload.retry) ?? 0,
    maximum: str(payload.mode) === 'normal' && maxRetries !== undefined ? maxRetries : '∞',
    delayMs: num(payload.delayMs) ?? 0,
    failure: str(asRecord(payload.failure).message) ?? '',
    started: event.type === 'llm/retry-started',
  }
}

/** Folded live stream state (ordered blocks + usage). */
interface StreamState {
  readonly blocks: AssistantBlock[]
  readonly usage: UsageTotals | undefined
  readonly active: boolean
}

/** Fold one StreamChunk into the running blocks (the dsh `updateChunk` shape). */
function applyChunk(state: StreamState, chunk: unknown): StreamState {
  const record = asRecord(chunk)
  const index = num(record.index) ?? 0
  const blocks = [...state.blocks]
  const previous = blocks[index]
  switch (str(record.type)) {
    case 'block-start':
      blocks[index] = str(record.blockType) === 'reasoning'
        ? { kind: 'reasoning', text: '' }
        : str(record.blockType) === 'tool-call'
          ? { kind: 'tool-call', callId: '', name: '', argsRaw: '' }
          : { kind: 'text', text: '' }
      return { ...state, blocks }
    case 'text-delta':
      blocks[index] = { kind: 'text', text: (previous?.kind === 'text' ? previous.text : '') + (str(record.text) ?? '') }
      return { ...state, blocks }
    case 'reasoning-delta':
      blocks[index] = { kind: 'reasoning', text: (previous?.kind === 'reasoning' ? previous.text : '') + (str(record.text) ?? '') }
      return { ...state, blocks }
    case 'tool-call-delta': {
      const name = str(record.name)
      blocks[index] = {
        kind: 'tool-call',
        callId: previous?.kind === 'tool-call' ? previous.callId : '',
        name: name ?? (previous?.kind === 'tool-call' ? previous.name : ''),
        argsRaw: (previous?.kind === 'tool-call' ? previous.argsRaw : '') + (str(record.argumentsDelta) ?? ''),
      }
      return { ...state, blocks }
    }
    case 'block-end': {
      const block = asRecord(record.block)
      const type = str(block.type)
      if (type === 'text') blocks[index] = { kind: 'text', text: str(block.text) ?? '' }
      else if (type === 'reasoning') blocks[index] = { kind: 'reasoning', text: str(block.text) ?? '' }
      else if (type === 'tool-call') {
        blocks[index] = { kind: 'tool-call', callId: str(block.id) ?? '', name: str(block.name) ?? '', argsRaw: str(block.arguments) ?? '' }
      }
      return { ...state, blocks }
    }
    case 'usage':
      return { ...state, usage: usageOf({ usage: record.usage }) ?? state.usage }
    default:
      return state
  }
}

/** The still-running assistant step folded from the live stream frames. */
interface LiveStep {
  readonly key: string
  readonly turn: number | undefined
  readonly step: number | undefined
  readonly startedAfterSeq: number
  readonly state: StreamState
  readonly time: number
}

/** Fold the live stream frames into at most one running step. A dense-index
 * break or a mismatched revision abandons the attempt (the dsh `accept`). */
function foldLiveStep(frames: readonly AssistantStreamFrame[]): LiveStep | undefined {
  let active: LiveStep | undefined
  let revision = 0
  let attemptId: unknown
  let nextIndex = 0
  for (const frame of frames) {
    if (frame.type === 'start') {
      const rev = num(frame.revision) ?? 0
      if (rev === 1 && revision !== 0) {
        active = undefined
        revision = 0
      }
      if (rev !== revision + 1) {
        active = undefined
        revision = rev
        continue
      }
      revision = rev
      attemptId = frame.attemptId
      active = {
        key: `live:${String(frame.attemptId)}`,
        turn: num(frame.turn),
        step: num(frame.step),
        startedAfterSeq: num(frame.startedAfterSeq) ?? 0,
        state: { blocks: [], usage: undefined, active: true },
        time: num(frame.time) ?? 0,
      }
      nextIndex = 0
      continue
    }
    if (frame.type === 'chunk') {
      const rev = num(frame.revision) ?? 0
      if (rev !== revision + 1 || frame.attemptId !== attemptId) continue
      revision = rev
      if (num(frame.index) !== nextIndex || active === undefined) {
        active = undefined
        continue
      }
      nextIndex += 1
      active = { ...active, time: num(frame.time) ?? active.time, state: applyChunk(active.state, frame.chunk) }
      continue
    }
    if (frame.attemptId === attemptId && active !== undefined) {
      active = { ...active, state: { ...active.state, active: false } }
    }
  }
  return active
}

/** The classification of one user/message id against the inbox claims (the dsh
 * `message` Definition): a human message claimed from `next-step` is steering;
 * a non-human message claimed from `next-turn` wakes a trigger; any other
 * non-human injection is context; everything else is an ordinary user prompt. */
function classifyUser(id: string | undefined, kind: string, inbox: InboxState): 'user' | 'steering' | 'trigger' | 'context' {
  if (kind === 'user') {
    return id !== undefined && inbox.stepClaimed.has(id) ? 'steering' : 'user'
  }
  return id !== undefined && inbox.turnClaimed.has(id) ? 'trigger' : 'context'
}

/**
 * Derive the ordered transcript rows from the durable event log and the live
 * assistant stream frames (LEDGER E: all 15 node kinds).
 * @param events - the backend-ordered durable events (snapshot then live).
 * @param frames - the live assistant stream frames consumed so far.
 * @returns one {@link TimelineRow} per rendered row, ordered for display.
 */
export function deriveTimeline(
  events: readonly SessionEventLike[],
  frames: readonly AssistantStreamFrame[],
): TimelineRow[] {
  const staged: Staged[] = []
  let inbox = EMPTY_INBOX
  const turnStart = new Map<number, { seq: number; time: number }>()
  const turnEnd = new Map<number, { seq: number; time: number; reason: unknown }>()
  const settledSteps = new Set<string>()
  const retryIndex = new Map<string, number>()
  const toolCalls = new Map<string, ToolAccumulator>()
  let lastSeq = 0
  // The ambient (not-yet-closed) turn: messages between turn/start and turn/end
  // carry no turn field of their own, so they inherit the current one.
  let ambientTurn: number | undefined

  const stage = (node: TimelineNode, turn: number | undefined, fold: FoldRole, sortSeq = node.seq, order = 0): void => {
    staged.push({ row: { node, turn, fold }, sortSeq, order })
    lastSeq = Math.max(lastSeq, node.seq)
  }

  for (const event of events) {
    const payload = payloadOf(event)
    const type = event.type
    const seq = event.seq
    const time = event.time
    const turn = turnValue(payload)

    if (type === 'agent/inbox/spliced') { inbox = applySplice(inbox, payload); continue }
    if (type === 'turn/start') { if (turn !== undefined) { turnStart.set(turn, { seq, time }); ambientTurn = turn } continue }
    if (type === 'turn/end') { if (turn !== undefined) { turnEnd.set(turn, { seq, time, reason: payload.reason }); ambientTurn = undefined } continue }

    if (type === 'user/message') {
      const source = asRecord(payload.source)
      const kind = str(source.kind) ?? 'user'
      if (kind === 'compact-checkpoint') continue
      const id = str(payload.id)
      const content = Array.isArray(payload.content) ? payload.content : []
      const msgTurn = turn ?? ambientTurn
      switch (classifyUser(id, kind, inbox)) {
        case 'user': stage({ kind: 'user', key: `u:${String(seq)}`, seq, time, text: textOfContent(content) }, msgTurn, 'none'); break
        case 'steering': stage({ kind: 'steering', key: `s:${String(seq)}`, seq, time, text: textOfContent(content) }, msgTurn, 'none'); break
        case 'trigger': stage({ kind: 'turn-trigger', key: `tt:${String(seq)}`, seq, time, source, content }, msgTurn, 'none'); break
        case 'context': stage({ kind: 'context', key: `ctx:${String(seq)}`, seq, time, content, source }, msgTurn, 'none'); break
      }
      continue
    }

    if (type === 'developer/message') {
      const message = asRecord(payload.message)
      stage({
        kind: 'context', key: `ctx:${String(seq)}`, seq, time,
        content: Array.isArray(message.content) ? message.content : [],
        source: asRecord(message.source),
      }, turn ?? ambientTurn, 'none')
      continue
    }

    if (type === 'system/message') {
      const text = systemTextOf(payload)
      if (text.trim() !== '') stage({ kind: 'system-prompt', key: `sp:${String(seq)}`, seq, time, text, update: false }, turn ?? ambientTurn, 'none')
      continue
    }

    if (type === 'assistant/message') {
      const message = asRecord(payload.message)
      const content = Array.isArray(payload.content) ? payload.content : message.content
      const blocks = blocksOf(content)
      const step = num(payload.step)
      if (turn !== undefined && step !== undefined) settledSteps.add(`${String(turn)}:${String(step)}`)
      const visible = blocks.some((block) =>
        block.kind === 'text' || block.kind === 'reasoning' || block.kind === 'image' || block.kind === 'other')
      if (visible) {
        stage({
          kind: 'assistant-step', key: `a:${String(seq)}`, seq, time, turn, blocks,
          streaming: false, messageId: str(message.id), usage: usageOf(payload),
        }, turn, 'process')
      }
      continue
    }

    if (type === 'tool/call') {
      const callId = str(payload.callId) ?? `t:${String(seq)}`
      const acc: ToolAccumulator = {
        callId, parentCallId: undefined, name: str(payload.name) ?? '',
        turn, time, seq, arguments: argsRawOf(payload.arguments), step: num(payload.step),
        children: [], result: undefined,
      }
      toolCalls.set(callId, acc)
      stage({
        kind: 'tool', key: `t:${callId}`, seq, time, turn,
        name: acc.name, summary: acc.arguments, block: finalizeCall(acc),
      }, turn, 'process')
      continue
    }

    if (type === 'tool/result') {
      // The real tool/result carries its pairing id only at `message.toolCallId`;
      // a top-level `callId` is not part of the durable shape.
      const message = asRecord(payload.message)
      const callId = str(payload.callId) ?? str(message.toolCallId) ?? ''
      const result = { ...payload, seq, time }
      const acc = toolCalls.get(callId)
      if (acc !== undefined) {
        acc.result = result
        const index = staged.findIndex((item) => item.row.node.kind === 'tool' && item.row.node.key === `t:${callId}`)
        if (index !== -1) {
          const node = staged[index].row.node
          if (node.kind === 'tool') {
            staged[index] = { ...staged[index], row: { ...staged[index].row, node: { ...node, block: finalizeCall(acc) } } }
          }
        }
      } else if (callId !== '') {
        // A window cut between the call and its result still shows the settled
        // card: synthesize a rooted result whose call head is unavailable (the
        // dsh fallbackState shape), rather than dropping the result silently.
        // The wire name travelled on the dropped `tool/call`, so the card falls
        // to the generic row and shows only the recorded result.
        const orphan: ToolAccumulator = {
          callId, parentCallId: undefined, name: '', turn, time, seq,
          arguments: '', step: num(payload.step), children: [], result,
        }
        toolCalls.set(callId, orphan)
        stage({
          kind: 'tool', key: `t:${callId}`, seq, time, turn,
          name: '', summary: '', block: finalizeCall(orphan),
        }, turn, 'process')
      }
      continue
    }

    if (type === 'tool/ptc-dispatch-start' || type === 'tool/ptc-dispatch') {
      const parentCallId = str(payload.parentCallId) ?? ''
      const subCallId = str(payload.subCallId) ?? ''
      // A dispatch parent may be a root call or another subcall (nested
      // dispatch, depth > 1), so the child index is walked recursively.
      const parent = findCall(toolCalls, parentCallId)
      if (parent !== undefined && subCallId !== '') {
        let child = parent.children.find(item => item.callId === subCallId)
        if (child === undefined) {
          child = {
            callId: subCallId, parentCallId, name: str(payload.name) ?? '', turn: parent.turn,
            time, seq, arguments: argsRawOf(payload.arguments), step: parent.step,
            children: [], result: undefined,
          }
          parent.children.push(child)
        }
        if (type === 'tool/ptc-dispatch') {
          // The PTC result's structured error rides at the result's top level
          // (the same sibling-of-message shape as a root tool/result).
          child.result = {
            message: { content: payload.content, isError: payload.isError },
            ...(payload.error === undefined ? {} : { error: payload.error }),
            ...(payload.meta === undefined ? {} : { meta: payload.meta }),
            seq, time,
          }
        }
        // A nested dispatch may hang under any call in the tree; re-finalize the
        // root that owns this subtree so the change surfaces. Walk up to the
        // accumulator whose id is a staged root key.
        const stagedToolKeys = new Set(staged.flatMap((item) => item.row.node.kind === 'tool' ? [item.row.node.key] : []))
        const owningRoot = [...toolCalls.values()].find((root) => stagedToolKeys.has(`t:${root.callId}`) && containsCall(root, subCallId))
        if (owningRoot !== undefined) {
          const index = staged.findIndex((item) => item.row.node.kind === 'tool' && item.row.node.key === `t:${owningRoot.callId}`)
          if (index !== -1) {
            const node = staged[index].row.node
            if (node.kind === 'tool') {
              staged[index] = { ...staged[index], row: { ...staged[index].row, node: { ...node, block: finalizeCall(owningRoot) } } }
            }
          }
        }
      }
      continue
    }

    if (type === 'command/run' || type === 'command/done') {
      const commandId = str(payload.commandId) ?? ''
      const key = `cmd:${commandId}`
      const name = str(payload.name) ?? ''
      const existing = staged.findIndex((item) => item.row.node.kind === 'command' && item.row.node.key === key)
      if (existing !== -1) {
        const node = staged[existing].row.node
        if (node.kind === 'command') {
          const outcome = type === 'command/done' ? str(payload.text) ?? str(payload.kind) : node.outcome
          staged[existing] = { ...staged[existing], row: { ...staged[existing].row, node: { ...node, outcome } } }
        }
        continue
      }
      // A compact command folds into the manual-compaction marker built from
      // the compaction events; no separate command card.
      if (name === 'compact') continue
      stage({
        kind: 'command', key, seq, time, turn, name,
        args: str(payload.args) ?? '',
        outcome: type === 'command/done' ? str(payload.text) ?? str(payload.kind) : undefined,
      }, turn, 'none')
      continue
    }

    if (type === 'compaction/start' || type === 'compaction/summary' || type === 'compaction/end') {
      // One compaction logs start -> summary -> end under one compactionId; the
      // summary carries the citation. Fold the lifecycle into a single marker
      // (start/end carry no summary, so staging each would paint disabled
      // "unavailable" duplicates).
      const compactionId = str(payload.compactionId) ?? ''
      const manual = str(payload.sourceCommandId) !== undefined
      const key = `${manual ? 'mc' : 'c'}:${compactionId === '' ? String(seq) : compactionId}`
      if (type !== 'compaction/summary') {
        // Only the summary row is the marker; start/end are lifecycle bookkeeping.
        continue
      }
      const facts = compactionOf(payload)
      const existing = staged.findIndex((item) => (item.row.node.kind === 'compaction' || item.row.node.kind === 'manual-compaction') && item.row.node.key === key)
      const node: TimelineNode = manual
        ? { kind: 'manual-compaction', key, seq, time, turn, summary: facts.summary }
        : {
            kind: 'compaction', key, seq, time, turn, summary: facts.summary,
            shadowedItemCount: facts.shadowedItemCount, shadowedTokenCount: facts.shadowedTokenCount,
          }
      if (existing === -1) stage(node, turn, 'none')
      else staged[existing] = { ...staged[existing], row: { ...staged[existing].row, node } }
      continue
    }

    if (type === 'llm/retry' || type === 'llm/retry-started') {
      const facts = retryOf(event)
      if (facts === undefined) continue
      const node: TimelineNode = {
        kind: 'model-retry', key: `r:${facts.retryId}`, seq, time, turn,
        retryState: facts.started ? 'started' : 'scheduled',
        retry: facts.retry, maximum: facts.maximum, delayMs: facts.delayMs, failure: facts.failure,
      }
      const existing = retryIndex.get(facts.retryId)
      if (existing === undefined) {
        retryIndex.set(facts.retryId, staged.length)
        stage(node, turn, 'none')
      } else {
        const prior = staged[existing].row.node
        if (prior.kind === 'model-retry') {
          // An `llm/retry-started` carries only retryId/retry/turn/step, so its
          // delayMs (0) and maximum ('∞') and failure ('') are absent facts —
          // keep the scheduled attempt's values rather than overwriting them.
          staged[existing] = {
            ...staged[existing],
            row: {
              ...staged[existing].row,
              node: {
                ...prior,
                retryState: facts.started ? 'started' : prior.retryState,
                retry: Math.max(prior.retry, facts.retry),
                maximum: facts.started ? prior.maximum : facts.maximum,
                delayMs: facts.started ? prior.delayMs : facts.delayMs,
                failure: facts.failure === '' ? prior.failure : facts.failure,
              },
            },
          }
        }
      }
      continue
    }

    // A recognized-but-unrendered durable type stays quiet (its surface is a
    // dock or pure bookkeeping). An event without an append `surfaceOp` (a
    // replacement, or a log-only record) is also quiet — dsh's unknown fallback
    // only matches append-surface events, so approval/asked, approval/decided,
    // subagent/descriptor, feedback/compaction-prune/goal records stay quiet.
    const surfaceOp = typeof event.surfaceOp === 'string' ? event.surfaceOp : undefined
    if (QUIET_TYPES.has(type) || surfaceOp !== 'append') continue

    stage({ kind: 'unknown', key: `x:${String(seq)}`, seq, time, typeName: type, payload }, turn, 'none')
  }

  // A still-scheduled chain whose turn closed without a start is cancelled.
  for (const index of retryIndex.values()) {
    const row = staged[index]
    const node = row.row.node
    if (node.kind === 'model-retry' && node.retryState === 'scheduled'
      && node.turn !== undefined && turnEnd.has(node.turn)) {
      staged[index] = { ...row, row: { ...row.row, node: { ...node, retryState: 'cancelled' } } }
    }
  }

  // A live assistant step renders at the tail until its settled message (for
  // the same turn:step) arrives.
  const live = foldLiveStep(frames)
  if (live !== undefined && live.state.active) {
    const stepKey = live.turn !== undefined && live.step !== undefined ? `${String(live.turn)}:${String(live.step)}` : undefined
    if (stepKey === undefined || !settledSteps.has(stepKey)) {
      stage({
        kind: 'assistant-step', key: live.key, seq: live.startedAfterSeq, time: live.time, turn: live.turn,
        blocks: live.state.blocks, streaming: true, messageId: undefined, usage: live.state.usage,
      }, live.turn, 'process', lastSeq + 1)
    }
  }

  return finalize(staged, turnStart, turnEnd)
}

/** Durable event types this timeline does not render as a row (their surfaces
 * live in other docks or are pure bookkeeping). */
const QUIET_TYPES: ReadonlySet<string> = new Set([
  'resident/title', 'session/title', 'session/title-llm-request', 'session/title-llm-failed',
  'job/registered', 'job/settled', 'todo/write', 'goal/change', 'goal/activation-changed',
  'schedule/change', 'plan/mode', 'deliverables/presented', 'model/selection', 'session/end-seed',
  'request/header', 'request/context', 'step/start', 'step/end', 'assistant/attempt', 'tool/result',
  'permission/preset', 'sandbox/mode', 'approval/policy', 'compaction/prune',
  'compaction/summary-error', 'feedback/message-put', 'feedback/message-delete',
  'subagent/catalog', 'agent/inbox/spliced', 'turn/start', 'turn/end', 'agent-preset/selected',
  'workflow/start', 'workflow/phase', 'workflow/log', 'workflow/agent-start', 'workflow/agent-end', 'workflow/end', 'tool-workflow/run-start', 'tool-workflow/agent-start', 'tool-workflow/agent-end', 'tool-workflow/run-end', 'workflow-obs/run', 'workflow-obs/phase', 'workflow-obs/agent', 'workflow-obs/agent-end', 'workflow-obs/control',
  // The turn's git-changes announce feeds the deliverables card (the raw
  // events fold reads the timeline, not these rows) — without this the
  // event rendered the internal type name as an unknown card (WEB-07).
  'workspace/changes',
])

/** Walk one turn's staged rows for the answer step and process boundaries. */
function analyzeTurn(
  staged: readonly Staged[],
  turn: number,
): { answerIndex: number | undefined; firstProcessSeq: number | undefined; openConflict: boolean } {
  let answerIndex: number | undefined
  let firstProcessSeq: number | undefined
  let openConflict = false
  for (let i = 0; i < staged.length; i += 1) {
    const item = staged[i]
    if (item.row.turn !== turn) continue
    const node = item.row.node
    if (item.row.fold === 'process') {
      firstProcessSeq ??= node.seq
      if (node.kind === 'assistant-step'
        && node.blocks.some((block) => block.kind === 'text' && block.text.trim() !== '')
        && !node.blocks.some((block) => block.kind === 'tool-call')) {
        answerIndex = i
      }
    }
    if ((node.kind === 'user' || node.kind === 'steering' || node.kind === 'turn-trigger')
      && firstProcessSeq !== undefined && node.seq > firstProcessSeq) {
      openConflict = true
    }
  }
  return { answerIndex, firstProcessSeq, openConflict }
}

/** Append the per-turn error / max-tokens / process / tail rows, mark the final
 * answer visible, and order the result for display. */
function finalize(
  staged: Staged[],
  turnStart: ReadonlyMap<number, { seq: number; time: number }>,
  turnEnd: ReadonlyMap<number, { seq: number; time: number; reason: unknown }>,
): TimelineRow[] {
  const turns: number[] = []
  const note = (turn: number | undefined): void => {
    if (turn !== undefined && !turns.includes(turn)) turns.push(turn)
  }
  for (const item of staged) note(item.row.turn)
  for (const turn of turnEnd.keys()) note(turn)

  const answerOf = new Map<number, number>()
  // The whole-turn usage (the dsh `deriveTurnTokenUsage`): sum every assistant
  // step's usage in the turn, not just the closing answer's.
  const usageOfTurn = new Map<number, UsageTotals>()
  for (const turn of turns) {
    const { answerIndex } = analyzeTurn(staged, turn)
    if (answerIndex !== undefined) answerOf.set(turn, answerIndex)
    let totals: UsageTotals | undefined
    for (const item of staged) {
      if (item.row.turn !== turn || item.row.node.kind !== 'assistant-step') continue
      const step = item.row.node.usage
      if (step === undefined) continue
      totals = totals === undefined ? step : addUsage(totals, step)
    }
    if (totals !== undefined) usageOfTurn.set(turn, totals)
  }

  // The closing answer step of its turn is not foldable process content.
  for (let i = 0; i < staged.length; i += 1) {
    const item = staged[i]
    const turn = item.row.turn
    if (turn !== undefined && answerOf.get(turn) === i) {
      staged[i] = { ...item, row: { ...item.row, fold: 'none' } }
    }
  }

  for (const turn of turns) {
    const end = turnEnd.get(turn)
    if (end === undefined) continue
    const start = turnStart.get(turn)
    const reasonKind = str(asRecord(end.reason).kind)
    const stopped = reasonKind === 'aborted' || reasonKind === 'interrupted'
    const failed = reasonKind === 'error'

    const failure = endFailure(end.reason)
    if (failure !== undefined) {
      staged.push({
        row: { node: { kind: 'turn-error', key: `te:${String(end.seq)}`, seq: end.seq, time: end.time, turn, code: failure.code, message: failure.message, stopped: failure.stopped }, turn, fold: 'none' },
        sortSeq: end.seq, order: 0,
      })
    }
    if (reasonKind === 'max-tokens') {
      staged.push({
        row: { node: { kind: 'turn-max-tokens', key: `mt:${String(end.seq)}`, seq: end.seq, time: end.time, turn }, turn, fold: 'none' },
        sortSeq: end.seq, order: 1,
      })
    }

    const answerIndex = answerOf.get(turn)
    const answerRow = answerIndex === undefined ? undefined : staged[answerIndex].row.node
    const actionText = answerRow?.kind === 'assistant-step'
      ? answerRow.blocks.flatMap((block) => block.kind === 'text' ? [block.text] : []).join('')
      : ''
    const usage = usageOfTurn.get(turn) ?? (answerRow?.kind === 'assistant-step' ? answerRow.usage : undefined)
    const { firstProcessSeq } = analyzeTurn(staged, turn)
    // The closing answer's reasoning is also process content (dsh: "reasoning
    // attached to the final answer remains process content"), so a turn whose
    // only process content is the answer's reasoning is still collapseable.
    const answerHasReasoning = answerRow?.kind === 'assistant-step'
      && answerRow.blocks.some((block) => block.kind === 'reasoning' && block.text.trim() !== '')
    const collapseable = (firstProcessSeq !== undefined || answerHasReasoning)
      && !stopped && !failed && reasonKind !== 'max-tokens'
    const elapsedMs = start !== undefined && !stopped && !failed ? Math.max(1000, end.time - start.time) : undefined
    const anchor = firstProcessSeq ?? (answerRow?.seq) ?? start?.seq ?? end.seq
    // A stop/failure label shows no duration; its clock is the close instant.
    const processTime = stopped || failed || start === undefined ? end.time : start.time

    staged.push({
      row: {
        node: { kind: 'turn-process', key: `tp:${String(end.seq)}`, seq: anchor, time: processTime, turn, elapsedMs, stopped, failed, collapseable },
        turn, fold: 'controller',
      },
      sortSeq: anchor, order: -1,
    })
    staged.push({
      row: {
        node: { kind: 'turn-tail', key: `tl:${String(end.seq)}`, seq: end.seq, time: end.time, turn, endSeq: end.seq, actionText, usage },
        turn, fold: 'none',
      },
      sortSeq: end.seq, order: 2,
    })
  }

  const indexed = staged.map((item, index) => ({ item, index }))
  indexed.sort((a, b) =>
    a.item.sortSeq - b.item.sortSeq || a.item.order - b.item.order || a.index - b.index)
  return indexed.map((entry) => entry.item.row)
}
