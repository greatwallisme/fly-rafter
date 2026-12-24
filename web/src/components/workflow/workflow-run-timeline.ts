/** Fold durable `tool-workflow/*` records into Chat rows (LEDGER K9; dsh
 * `ui-workflow-run` Definition, adapted to fr's flat durable event log).
 *
 * The base timeline (`timeline.ts`) treats all workflow records as quiet
 * bookkeeping; this module derives the independent run nodes and merges them
 * back into Chat order (anchored at `tool-workflow/run-start`'s seq). A tail
 * page without the matching run-start ignores its update records, matching
 * dsh's pending-until-prepend contract.
 */

import type { SessionSummaryRow } from '../../api/rpc.ts'
import type { SessionEventLike } from '../../api/stream.ts'
import { payloadOf, type TimelineNode, type TimelineRow } from '../timeline.ts'
import {
  projectWorkflowRun,
  type WorkflowRunMemberState,
  type WorkflowRunNode,
} from './workflow-run-data.ts'

const WORKFLOW_RECORD_TYPES: ReadonlySet<string> = new Set([
  'tool-workflow/run-start',
  'tool-workflow/agent-start',
  'tool-workflow/agent-end',
  'tool-workflow/run-end',
])

/** One merged Chat row: the base timeline row or a workflow-run node row. */
export type ChatTimelineRow =
  | TimelineRow
  | {
      readonly node: WorkflowRunNode
      readonly turn: number | undefined
      readonly fold: 'none'
    }

interface RunEntry {
  readonly startSeq: number
  readonly startTime: number
  readonly turn: number | undefined
  readonly memberIndex: Map<number, number[]>
  readonly state: {
    readonly name: string
    stopReason: string | undefined
    readonly members: WorkflowRunMemberState[]
  }
}

/**
 * Whether a workflow member's child session is a live locally available
 * subagent child of the addressed parent (the dsh member navigation boundary).
 * @param rows - current session list rows.
 * @param parentSessionId - the session the workflow ran in.
 * @param childId - the member's observed child session id.
 * @returns true only for a running subagent row owned by the parent.
 */
export function workflowMemberAvailable(
  rows: readonly SessionSummaryRow[],
  parentSessionId: string | undefined,
  childId: string,
): boolean {
  if (parentSessionId === undefined) return false
  return rows.some((row) => row.sessionId === childId
    && row.parentSessionId === parentSessionId
    && row.origin === 'subagent'
    && row.running)
}

function recordOf(value: unknown): Record<string, unknown> {
  return typeof value === 'object' && value !== null ? value as Record<string, unknown> : {}
}

function str(value: unknown): string | undefined {
  return typeof value === 'string' ? value : undefined
}

function num(value: unknown): number | undefined {
  return typeof value === 'number' && Number.isFinite(value) ? value : undefined
}

function idOf(value: unknown): string | undefined {
  if (typeof value === 'string') return value
  if (typeof value === 'number' && Number.isFinite(value)) return String(value)
  return undefined
}

function turnOf(payload: Record<string, unknown>): number | undefined {
  const turn = num(payload.turn)
  return turn !== undefined && Number.isInteger(turn) && turn >= 1 ? turn : undefined
}

function turnEndReasonKind(event: SessionEventLike): { turn: number | undefined; kind: string | undefined } {
  const payload = payloadOf(event)
  const reason = recordOf(payload.reason)
  return { turn: turnOf(payload), kind: str(reason.kind) }
}

/**
 * Derive one independent Chat row per durable top-level workflow run.
 * @param events - backend-ordered durable session events.
 * @returns workflow-run rows sorted by their run-start sequence.
 */
export function deriveWorkflowRunRows(events: readonly SessionEventLike[]): readonly Extract<ChatTimelineRow, { node: WorkflowRunNode }>[] {
  const runs = new Map<string, RunEntry>()
  const turnEnds = new Map<number, string | undefined>()
  let ambientTurn: number | undefined

  for (const event of events) {
    if (event.type === 'turn/start') {
      const turn = turnOf(payloadOf(event))
      if (turn !== undefined) ambientTurn = turn
      continue
    }
    if (event.type === 'turn/end') {
      const { turn, kind } = turnEndReasonKind(event)
      if (turn !== undefined) {
        turnEnds.set(turn, kind)
        ambientTurn = undefined
      }
      continue
    }
    if (!WORKFLOW_RECORD_TYPES.has(event.type)) {
      if (event.type === 'workflow-obs/agent') {
        const payload = payloadOf(event)
        const runId = idOf(payload.runId)
        const seq = num(payload.seq)
        const childId = str(payload.childId)
        const run = runId === undefined ? undefined : runs.get(runId)
        if (run !== undefined && seq !== undefined && childId !== undefined) {
          // fr-own `restart-agent` swaps the child and records the new id in
          // workflow-obs/agent (tool-workflow/agent-start stays the original).
          for (const index of run.memberIndex.get(seq) ?? []) {
            const member = run.state.members[index]
            if (member !== undefined) run.state.members[index] = { ...member, childId }
          }
        }
      }
      continue
    }
    const payload = payloadOf(event)
    const runId = idOf(payload.runId)
    if (runId === undefined) continue

    if (event.type === 'tool-workflow/run-start') {
      if (!runs.has(runId)) {
        runs.set(runId, {
          startSeq: event.seq,
          startTime: event.time,
          turn: ambientTurn,
          memberIndex: new Map(),
          state: { name: str(payload.name) ?? '', stopReason: undefined, members: [] },
        })
      }
      continue
    }

    const run = runs.get(runId)
    if (run === undefined) continue

    if (event.type === 'tool-workflow/agent-start') {
      const seq = num(payload.seq)
      const label = str(payload.label)
      const childId = str(payload.childId)
      if (seq === undefined || label === undefined || childId === undefined) continue
      const phase = str(payload.phase)
      const index = run.state.members.length
      run.state.members.push({
        seq,
        label,
        childId,
        ...phase === undefined ? {} : { phase },
      })
      const indexes = run.memberIndex.get(seq)
      if (indexes === undefined) run.memberIndex.set(seq, [index])
      else indexes.push(index)
      continue
    }

    if (event.type === 'tool-workflow/agent-end') {
      const seq = num(payload.seq)
      const outcome = str(payload.outcome)
      if (seq === undefined || outcome === undefined) continue
      for (const index of run.memberIndex.get(seq) ?? []) {
        const member = run.state.members[index]
        if (member !== undefined) run.state.members[index] = { ...member, outcome }
      }
      continue
    }

    // A terminal run-end record with a corrupt/absent stopReason must not leave
    // the run pretending to run forever: settle it as failed.
    run.state.stopReason = str(payload.stopReason) ?? 'error'
  }

  const rows: Extract<ChatTimelineRow, { node: WorkflowRunNode }>[] = []
  for (const [runId, run] of runs) {
    const reasonKind = run.turn === undefined ? undefined : turnEnds.get(run.turn)
    const interrupted = run.state.stopReason === undefined
      && (reasonKind === 'interrupted' || reasonKind === 'forked')
    rows.push({
      node: {
        kind: 'workflow-run',
        key: `wf:${runId}`,
        seq: run.startSeq,
        time: run.startTime,
        data: projectWorkflowRun(run.state, interrupted),
      },
      turn: run.turn,
      fold: 'none',
    })
  }
  return rows.sort((left, right) => left.node.seq - right.node.seq)
}

/**
 * Merge workflow-run rows into the base timeline order (both are ordered by
 * their anchor sequence; base row ties keep their original order).
 * @param base - rows from `deriveTimeline`.
 * @param workflow - rows from `deriveWorkflowRunRows`.
 * @returns the merged Chat timeline.
 */
export function mergeWorkflowTimelineRows(
  base: readonly TimelineRow[],
  workflow: readonly Extract<ChatTimelineRow, { node: WorkflowRunNode }>[],
): readonly ChatTimelineRow[] {
  if (workflow.length === 0) return base
  const merged: ChatTimelineRow[] = []
  let nextWorkflow = 0
  for (const row of base) {
    while (nextWorkflow < workflow.length) {
      const workflowRow = workflow[nextWorkflow]
      if (workflowRow === undefined || workflowRow.node.seq > row.node.seq) break
      merged.push(workflowRow)
      nextWorkflow += 1
    }
    merged.push(row)
  }
  while (nextWorkflow < workflow.length) {
    const workflowRow = workflow[nextWorkflow]
    if (workflowRow !== undefined) merged.push(workflowRow)
    nextWorkflow += 1
  }
  return merged
}

/** The public node union consumed by the Chat renderer. */
export type ChatTimelineNode = TimelineNode | WorkflowRunNode
