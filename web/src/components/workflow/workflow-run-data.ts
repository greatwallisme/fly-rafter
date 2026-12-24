/** Durable workflow-run node model (LEDGER K9; dsh
 * `ui-workflow-run/src/client/workflow-definition.ts` ported to fr's flat
 * durable event log).
 *
 * The four `tool-workflow/*` records fold into one top-level run node with
 * phase groups in first-member order. A missing terminal record stays
 * `running` unless the owning turn was abandoned (`interrupted`/`forked`);
 * member settlement only changes status and never removes or reorders rows.
 */

/** Status shown for a workflow run, phase, or member. */
export type WorkflowRunStatus = 'running' | 'completed' | 'failed' | 'cancelled' | 'interrupted'

/** One started member of a workflow run. */
export interface WorkflowRunMemberData {
  readonly seq: number
  readonly label: string
  readonly childId: string
  readonly status: WorkflowRunStatus
}

/** One exact phase identity and its members. */
export interface WorkflowRunPhaseData {
  readonly key: string
  readonly phase: string | null
  readonly members: readonly WorkflowRunMemberData[]
}

/** The final keyed Chat payload for one workflow run. */
export interface WorkflowRunData {
  readonly name: string
  readonly status: WorkflowRunStatus
  readonly phases: readonly WorkflowRunPhaseData[]
}

/** One folded workflow-run conversation node (the dsh `workflow-run` kind). */
export interface WorkflowRunNode {
  readonly kind: 'workflow-run'
  readonly key: string
  readonly seq: number
  readonly time: number
  readonly data: WorkflowRunData
}

/** One member while records fold (outcome absent until `agent-end`). */
export interface WorkflowRunMemberState {
  readonly seq: number
  readonly label: string
  readonly phase?: string
  readonly childId: string
  readonly outcome?: string
}

/** Mutable-array state carried between folded record events. */
export interface WorkflowRunState {
  readonly name: string
  readonly stopReason?: string
  readonly members: readonly WorkflowRunMemberState[]
}

/**
 * Build a collision-free phase key preserving absent (`null`) versus empty
 * string identity (the dsh `workflowPhaseKey`).
 * @param phase - exact phase string, or null for an omitted field.
 * @returns the stable renderer key for that phase identity.
 */
export function workflowPhaseKey(phase: string | null): string {
  return phase === null ? 'missing' : `value:${phase.length}:${phase}`
}

function statusFromStopReason(stopReason: string): WorkflowRunStatus {
  switch (stopReason) {
    case 'completed': return 'completed'
    case 'cancelled': return 'cancelled'
    case 'error': return 'failed'
    default: return 'failed'
  }
}

function statusFromOutcome(outcome: string): WorkflowRunStatus {
  switch (outcome) {
    case 'completed': return 'completed'
    case 'cancelled': return 'cancelled'
    case 'failed': return 'failed'
    default: return 'failed'
  }
}

/**
 * Project the folded run state into the renderer payload.
 * @param state - folded run start/member/terminal facts.
 * @param interrupted - whether the owning turn was abandoned before a
 * terminal record arrived.
 * @returns phases in first-member order and member statuses.
 */
export function projectWorkflowRun(state: WorkflowRunState, interrupted: boolean): WorkflowRunData {
  const phases = new Map<string, { phase: string | null; members: WorkflowRunMemberData[] }>()
  for (const member of state.members) {
    const phase = member.phase === undefined ? null : member.phase
    const key = workflowPhaseKey(phase)
    let group = phases.get(key)
    if (group === undefined) {
      group = { phase, members: [] }
      phases.set(key, group)
    }
    group.members.push({
      seq: member.seq,
      label: member.label,
      childId: member.childId,
      status: member.outcome === undefined
        ? interrupted ? 'interrupted' : 'running'
        : statusFromOutcome(member.outcome),
    })
  }
  return {
    name: state.name,
    status: state.stopReason === undefined
      ? interrupted ? 'interrupted' : 'running'
      : statusFromStopReason(state.stopReason),
    phases: [...phases].map(([key, phase]) => ({
      key,
      phase: phase.phase,
      members: phase.members,
    })),
  }
}
