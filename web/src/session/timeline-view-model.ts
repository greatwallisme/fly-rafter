/** Pure timeline view-model selectors for the app surface (M4). */

import { displayTitleOf } from '../components/presentation.ts'
import { submittedPlansOf, type SubmittedPlan } from '../components/plan/PlanCards.tsx'
import { turnDeliverablesOf, type TurnDeliverables } from '../api/deliverables.ts'
import { deriveStats, type FoldRow } from '../components/stats/stat-format.ts'
import { deriveTimeline } from '../components/timeline.ts'
import type { ReadOnlyReason } from '../components/SubagentLineage.tsx'
import type { SessionSummaryRow } from '../api/rpc.ts'
import type { TimelineState } from '../state/app-store.ts'

/** The read-only composer decision (the dsh `selectReadOnlySubagent`). */
export function readOnlyReasonOf(
  row: { readonly origin?: 'subagent' } | undefined,
  identity: unknown,
): ReadOnlyReason | undefined {
  if (row?.origin !== 'subagent') return undefined
  if (identity === undefined || identity === null) return 'unknown'
  if (typeof identity !== 'object') return 'unknown'
  const mode = (identity as Record<string, unknown>).mode
  if (mode === 'one-shot') return 'one-shot'
  if (mode !== 'continuable') return 'unknown'
  return undefined
}

/** Adapt a session timeline to the stats fold's row shape. */
export function timelineFoldRows(timeline: TimelineState): FoldRow[] {
  const rows: FoldRow[] = []
  for (const row of deriveTimeline(timeline.events, timeline.assistant)) {
    const node = row.node
    if (node.kind === 'assistant-step') {
      rows.push({
        kind: 'assistant',
        turn: node.turn,
        ttftMs: null,
        decodeMs: null,
        outputTokens: node.usage?.outputTokens ?? null,
      })
    }
  }
  return rows
}

export interface TimelineView {
  readonly turnDeliverables: Map<number, TurnDeliverables>
  readonly turnProducedPaths: Map<number, readonly string[]>
  readonly submittedPlans: readonly SubmittedPlan[]
  readonly plansByTurn: Map<number, SubmittedPlan[]>
  readonly statsFallback: ReturnType<typeof deriveStats>
}

/** Derives every timeline-derived card/stats map in one selector pass. */
export function deriveTimelineView(timeline: TimelineState): TimelineView {
  const turnDeliverables = new Map(
    turnDeliverablesOf(timeline.events).map((row) => [row.turn, row]),
  )
  const turnProducedPaths = new Map(
    [...turnDeliverables].map(([turn, row]) => [turn, row.presented.map((file) => file.path)]),
  )
  const submittedPlans = submittedPlansOf(timeline.events)
  const plansByTurn = new Map<number, SubmittedPlan[]>()
  for (const plan of submittedPlans) {
    const list = plansByTurn.get(plan.turn) ?? []
    list.push(plan)
    plansByTurn.set(plan.turn, list)
  }
  return {
    turnDeliverables,
    turnProducedPaths,
    submittedPlans,
    plansByTurn,
    statsFallback: deriveStats(timelineFoldRows(timeline)),
  }
}

/** The conversation phase decision (dsh `conversationPhase`). */
export function deriveConversationPhase(
  panel: string,
  conversationTab: string,
  events: TimelineState['events'],
  assistantCount: number,
  sessionRunning: boolean,
): { hasTurn: boolean, phase: 'hero' | 'active', hero: boolean } {
  const hasTurn = panel === 'chat'
    && conversationTab === 'chat'
    && events.some((event) => event.type === 'turn/start')
  const phase: 'hero' | 'active' = !hasTurn && !sessionRunning && assistantCount === 0
    ? 'hero'
    : 'active'
  return { hasTurn, phase, hero: phase === 'hero' }
}

/** Header display titles and lineage resolution. */
export function deriveHeaderTitles(
  selectedRow: SessionSummaryRow | undefined,
  selectedId: string | undefined,
  liveTitle: string | undefined,
  rows: readonly SessionSummaryRow[],
): {
  headerTitle: string
  headerParent: SessionSummaryRow | undefined
  headerParentTitle: string | undefined
} {
  const headerTitle = selectedRow === undefined || selectedId === undefined
    ? '新会话'
    : displayTitleOf(liveTitle ?? selectedRow.title, selectedRow.cwd, selectedId)
  const headerParent = selectedRow?.parentSessionId === undefined
    ? undefined
    : rows.find((row) => row.sessionId === selectedRow.parentSessionId)
  const headerParentTitle = headerParent === undefined
    ? undefined
    : displayTitleOf(headerParent.title, headerParent.cwd, headerParent.sessionId)
  return { headerTitle, headerParent, headerParentTitle }
}
