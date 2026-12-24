/** LEDGER K9 workflow-run Chat node: durable record fold, quiet base
 * timeline, status-driven run/phase disclosure, and live member navigation.
 * Static rendering uses react-dom/server like the rest of the web vitest
 * suite (no jsdom dependency); the disclosure state machine is tested pure.
 */

import { describe, expect, it } from 'vitest'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import type { SessionSummaryRow } from '../../src/api/rpc.ts'
import type { AssistantStreamFrame, SessionEventLike } from '../../src/api/stream.ts'
import { ChatFlow } from '../../src/components/ChatFlow.tsx'
import { deriveTimeline } from '../../src/components/timeline.ts'
import {
  advanceWorkflowDisclosureState,
  collapseWorkflowDisclosure,
  initialWorkflowDisclosureState,
  workflowPhaseDisclosureFacts,
  workflowPhaseStatusSummary,
  workflowRunDisclosureFacts,
  WorkflowRunRow,
} from '../../src/components/workflow/WorkflowRunRow.tsx'
import {
  projectWorkflowRun,
  workflowPhaseKey,
  type WorkflowRunData,
} from '../../src/components/workflow/workflow-run-data.ts'
import {
  deriveWorkflowRunRows,
  mergeWorkflowTimelineRows,
  workflowMemberAvailable,
} from '../../src/components/workflow/workflow-run-timeline.ts'
import { workflowRunTranslate } from '../../src/components/workflow/workflow-run-locales.ts'

function ev(seq: number, type: string, data: Record<string, unknown> = {}, time = seq * 1000): SessionEventLike {
  return { seq, time, type, data }
}

function renderRow(data: WorkflowRunData, props: Record<string, unknown> = {}): string {
  return renderToStaticMarkup(createElement(WorkflowRunRow, { data, ...props }))
}

function renderChat(events: readonly SessionEventLike[], extra: Record<string, unknown> = {}):
string {
  return renderToStaticMarkup(createElement(ChatFlow, {
    sessionId: 'parent',
    timeline: { events, cursor: 0, hasMore: false, assistant: [] as readonly AssistantStreamFrame[], terminal: undefined },
    ...extra,
  }))
}

function completeEvents(): SessionEventLike[] {
  return [
    ev(1, 'turn/start', { turn: 1 }),
    ev(2, 'step/start', { turn: 1, step: 1 }),
    ev(3, 'tool-workflow/run-start', { runId: 'run-1', name: 'audit' }),
    ev(4, 'tool-workflow/agent-start', {
      runId: 'run-1', seq: 1, label: 'first', phase: '', childId: 'child-1',
    }),
    ev(5, 'tool-workflow/agent-start', {
      runId: 'run-1', seq: 2, label: 'second', childId: 'child-2',
    }),
    ev(6, 'tool-workflow/agent-end', { runId: 'run-1', seq: 1, outcome: 'completed' }),
    ev(7, 'tool-workflow/agent-end', { runId: 'run-1', seq: 2, outcome: 'failed' }),
    ev(8, 'tool-workflow/run-end', { runId: 'run-1', stopReason: 'error' }),
    ev(9, 'step/end', { turn: 1, step: 1 }),
    ev(10, 'turn/end', { turn: 1, reason: { kind: 'completed' } }),
  ]
}

describe('workflow-run data projection', () => {
  it('groups exact phase identities in first-member order and keeps terminal members', () => {
    expect(projectWorkflowRun({
      name: 'audit',
      stopReason: 'error',
      members: [
        { seq: 1, label: 'first', phase: '', childId: 'child-1', outcome: 'completed' },
        { seq: 2, label: 'second', childId: 'child-2', outcome: 'failed' },
      ],
    }, false)).toEqual({
      name: 'audit',
      status: 'failed',
      phases: [
        {
          key: 'value:0:',
          phase: '',
          members: [{ seq: 1, label: 'first', childId: 'child-1', status: 'completed' }],
        },
        {
          key: 'missing',
          phase: null,
          members: [{ seq: 2, label: 'second', childId: 'child-2', status: 'failed' }],
        },
      ],
    })
    expect(workflowPhaseKey('')).toBe('value:0:')
    expect(workflowPhaseKey(null)).toBe('missing')
    expect(workflowPhaseKey('Research')).toBe('value:8:Research')
  })

  it('projects missing terminal facts as interrupted once the owning turn is abandoned', () => {
    const data = projectWorkflowRun({
      name: 'audit',
      members: [{ seq: 1, label: 'worker', childId: 'child-1' }],
    }, true)
    expect(data).toEqual({
      name: 'audit',
      status: 'interrupted',
      phases: [{
        key: 'missing',
        phase: null,
        members: [{ seq: 1, label: 'worker', childId: 'child-1', status: 'interrupted' }],
      }],
    })
  })
})

describe('deriveWorkflowRunRows', () => {
  it('folds run-start/member/run-end records into one run node anchored at run-start', () => {
    const rows = deriveWorkflowRunRows(completeEvents())
    expect(rows).toHaveLength(1)
    expect(rows[0]?.node.seq).toBe(3)
    expect(rows[0]?.node.key).toBe('wf:run-1')
    expect(rows[0]?.turn).toBe(1)
    expect(rows[0]?.fold).toBe('none')
    expect(rows[0]?.node.data).toEqual({
      name: 'audit',
      status: 'failed',
      phases: [
        {
          key: 'value:0:',
          phase: '',
          members: [{ seq: 1, label: 'first', childId: 'child-1', status: 'completed' }],
        },
        {
          key: 'missing',
          phase: null,
          members: [{ seq: 2, label: 'second', childId: 'child-2', status: 'failed' }],
        },
      ],
    })
  })

  it('ignores an update tail without the unique run-start until replay supplies it', () => {
    const tail = completeEvents().slice(3)
    expect(deriveWorkflowRunRows(tail)).toEqual([])
    const replay = [...completeEvents().slice(0, 3), ...tail]
    expect(deriveWorkflowRunRows(replay)).toEqual(deriveWorkflowRunRows(completeEvents()))
  })

  it('uses observed member outcomes and retains a zero-member completed run', () => {
    const rows = deriveWorkflowRunRows([
      ev(1, 'turn/start', { turn: 1 }),
      ev(2, 'tool-workflow/run-start', { runId: 'empty', name: 'empty' }),
      ev(3, 'tool-workflow/run-end', { runId: 'empty', stopReason: 'completed' }),
      ev(4, 'turn/end', { turn: 1, reason: { kind: 'completed' } }),
    ])
    expect(rows[0]?.node.data).toEqual({ name: 'empty', status: 'completed', phases: [] })
  })

  it('keeps a background run running after a normally aborted turn', () => {
    const background = [
      ev(1, 'turn/start', { turn: 1 }),
      ev(2, 'tool-workflow/run-start', { runId: 'run-1', name: 'audit' }),
      ev(3, 'tool-workflow/agent-start', {
        runId: 'run-1', seq: 1, label: 'worker', childId: 'child-1',
      }),
      ev(4, 'turn/end', { turn: 1, reason: { kind: 'aborted', reason: { kind: 'user' } } }),
    ]
    expect(deriveWorkflowRunRows(background)[0]?.node.data).toMatchObject({
      status: 'running',
      phases: [{ members: [{ status: 'running' }] }],
    })
    const settled = deriveWorkflowRunRows([
      ...background,
      ev(5, 'tool-workflow/agent-end', { runId: 'run-1', seq: 1, outcome: 'completed' }),
      ev(6, 'tool-workflow/run-end', { runId: 'run-1', stopReason: 'completed' }),
    ])
    expect(settled[0]?.node.data).toMatchObject({
      status: 'completed',
      phases: [{ members: [{ status: 'completed' }] }],
    })
  })

  it('settles a malformed terminal run-end as failed instead of leaving it running', () => {
    const rows = deriveWorkflowRunRows([
      ev(1, 'turn/start', { turn: 1 }),
      ev(2, 'tool-workflow/run-start', { runId: 'run-1', name: 'audit' }),
      ev(3, 'tool-workflow/run-end', { runId: 'run-1' }),
    ])
    expect(rows[0]?.node.data.status).toBe('failed')
  })

  it('tracks a restarted member childId from the fr-own workflow-obs/agent record', () => {
    const rows = deriveWorkflowRunRows([
      ev(1, 'turn/start', { turn: 1 }),
      ev(2, 'tool-workflow/run-start', { runId: 'run-1', name: 'audit' }),
      ev(3, 'tool-workflow/agent-start', {
        runId: 'run-1', seq: 1, label: 'worker', childId: 'child-a',
      }),
      ev(4, 'workflow-obs/agent', {
        runId: 'run-1', seq: 1, attempt: 1, label: 'worker', childId: 'child-a',
      }),
      ev(5, 'workflow-obs/agent-end', {
        runId: 'run-1', seq: 1, attempt: 1, childId: 'child-a', outcome: 'cancelled', reason: 'restarted',
      }),
      ev(6, 'workflow-obs/agent', {
        runId: 'run-1', seq: 1, attempt: 2, label: 'worker', childId: 'child-b',
      }),
    ])
    const data = rows[0]?.node.data
    expect(data?.status).toBe('running')
    expect(data?.phases[0]?.members[0]?.childId).toBe('child-b')
  })

  it.each(['interrupted', 'forked'] as const)(
    'marks an unterminated run interrupted when the owning turn ends %s',
    (kind) => {
      const rows = deriveWorkflowRunRows([
        ev(1, 'turn/start', { turn: 1 }),
        ev(2, 'tool-workflow/run-start', { runId: 'run-1', name: 'audit' }),
        ev(3, 'tool-workflow/agent-start', {
          runId: 'run-1', seq: 1, label: 'worker', childId: 'child-1',
        }),
        ev(4, 'turn/end', { turn: 1, reason: { kind } }),
      ])
      expect(rows[0]?.node.data).toMatchObject({
        status: 'interrupted',
        phases: [{ members: [{ status: 'interrupted' }] }],
      })
    },
  )
})

describe('workflow records stay quiet in the base timeline and merge in order', () => {
  it('never paints workflow records as unknown surfaces and merges the run row by anchor seq', () => {
    const events = [
      ev(1, 'turn/start', { turn: 1 }),
      ev(2, 'user/message', { id: 'u1', source: { kind: 'user' }, content: [{ type: 'text', text: 'go' }] }),
      ev(3, 'tool-workflow/run-start', { runId: 'run-1', name: 'audit' }),
      ev(4, 'tool-workflow/agent-start', {
        runId: 'run-1', seq: 1, label: 'worker', childId: 'child-1',
      }),
      ev(5, 'workflow-obs/run', { runId: 'run-1', name: 'audit' }),
      ev(6, 'workflow-obs/control', { runId: 'run-1', action: 'pause' }),
      ev(7, 'tool-workflow/run-end', { runId: 'run-1', stopReason: 'completed' }),
      ev(8, 'turn/end', { turn: 1, reason: { kind: 'completed' } }),
    ]
    const base = deriveTimeline(events, [])
    expect(base.some((row) => row.node.kind === 'unknown')).toBe(false)
    const workflow = deriveWorkflowRunRows(events)
    const merged = mergeWorkflowTimelineRows(base, workflow)
    expect(merged.map((row) => row.node.kind)).toContain('workflow-run')
    expect(merged.some((row) => row.node.kind === 'unknown')).toBe(false)
    const seqs = merged.map((row) => row.node.seq)
    expect(seqs).toEqual([...seqs].sort((left, right) => left - right))
    expect(merged.find((row) => row.node.kind === 'workflow-run')?.node.seq).toBe(3)
  })
})

describe('workflow member navigation boundary', () => {
  const row = (overrides: Partial<SessionSummaryRow>): SessionSummaryRow => ({
    sessionId: 'child-1',
    updatedAt: 1,
    agentAvailable: false,
    running: true,
    blank: false,
    parentSessionId: 'parent',
    origin: 'subagent',
    ...overrides,
  })

  it('accepts only a running subagent child owned by the addressed parent', () => {
    const rows = [
      row({ sessionId: 'child-1' }),
      row({ sessionId: 'non-subagent', origin: undefined }),
      row({ sessionId: 'other-parent', parentSessionId: 'other' }),
      row({ sessionId: 'not-running', running: false }),
    ]
    expect(workflowMemberAvailable(rows, 'parent', 'child-1')).toBe(true)
    expect(workflowMemberAvailable(rows, 'parent', 'non-subagent')).toBe(false)
    expect(workflowMemberAvailable(rows, 'parent', 'other-parent')).toBe(false)
    expect(workflowMemberAvailable(rows, 'parent', 'not-running')).toBe(false)
    expect(workflowMemberAvailable(rows, undefined, 'child-1')).toBe(false)
  })
})

describe('WorkflowRunRow presentation and status-driven disclosure', () => {
  const running: WorkflowRunData = {
    name: 'audit',
    status: 'running',
    phases: [{
      key: 'research',
      phase: 'Research',
      members: [
        { seq: 1, label: 'first', childId: 'child-1', status: 'running' },
        { seq: 2, label: 'second', childId: 'child-2', status: 'running' },
      ],
    }],
  }

  it('opens running and abnormal runs, including their phases and members', () => {
    const runningHtml = renderRow(running, {
      isMemberNavigable: () => true,
      onOpenMember: () => {},
    })
    expect(runningHtml).toContain('data-workflow-run')
    expect(runningHtml).toContain('data-run-status="running"')
    expect(runningHtml).toContain('Research')
    expect(runningHtml).toContain('运行中 2')
    expect(runningHtml).toContain('first')
    expect(runningHtml).toContain('aria-label="打开 first"')

    const failedHtml = renderRow({
      name: 'audit',
      status: 'failed',
      phases: [{ key: 'missing', phase: null, members: [{ seq: 1, label: 'bad', childId: 'child-1', status: 'failed' }] }],
    })
    expect(failedHtml).toContain('data-run-status="failed"')
    expect(failedHtml).toContain('未分阶段')
    expect(failedHtml).toContain('bad')
    expect(failedHtml).toContain('失败 1')
  })

  it('keeps completed clean runs folded while zero-member runs explain their empty state when opened', () => {
    const completed = renderRow({
      name: 'audit',
      status: 'completed',
      phases: [{ key: 'missing', phase: null, members: [{ seq: 1, label: 'finished', childId: 'child-1', status: 'completed' }] }],
    })
    expect(completed).toContain('data-run-status="completed"')
    expect(completed).toContain('1 个成员')
    expect(completed).toContain('已完成')
    expect(completed).not.toContain('finished')

    const empty = renderRow({ name: 'empty', status: 'running', phases: [] })
    expect(empty).toContain('没有启动成员')
  })

  it('only turns a running available member into an open-session button', () => {
    const navigable = renderRow(running, {
      isMemberNavigable: (member: { childId: string }) => member.childId === 'child-1',
      onOpenMember: () => {},
    })
    expect(navigable).toContain('aria-label="打开 first"')
    expect(navigable).not.toContain('aria-label="打开 second"')
    expect(navigable).toContain('data-member-status="running"')

    const completedMember = renderRow({
      name: 'audit',
      status: 'failed',
      phases: [{
        key: 'missing',
        phase: null,
        members: [
          { seq: 1, label: 'finished', childId: 'child-1', status: 'completed' },
          { seq: 2, label: 'bad', childId: 'child-2', status: 'failed' },
        ],
      }],
    }, { isMemberNavigable: () => true, onOpenMember: () => {} })
    expect(completedMember).not.toContain('aria-label="打开 finished"')
    expect(completedMember).toContain('finished')
  })

  it('preserves manual disclosure choices and defers a clean completion collapse while focused', () => {
    const runningFacts = { mode: 'running', activityCount: 1 } as const
    const cleanFacts = { mode: 'clean', activityCount: 1 } as const
    const abnormalFacts = { mode: 'abnormal', activityCount: 1 } as const

    const initial = initialWorkflowDisclosureState(runningFacts)
    expect(initial.open).toBe(true)
    const closed = { ...initial, open: false }
    expect(advanceWorkflowDisclosureState(closed, runningFacts, false)).toBe(closed)

    const deferred = advanceWorkflowDisclosureState(initial, cleanFacts, true)
    expect(deferred.open).toBe(true)
    expect(deferred.pendingCleanCollapse).toBe(true)
    expect(collapseWorkflowDisclosure(deferred).open).toBe(false)
    expect(advanceWorkflowDisclosureState(initial, cleanFacts, false).open).toBe(false)

    const abnormal = advanceWorkflowDisclosureState({ ...initial, open: false }, abnormalFacts, true)
    expect(abnormal.open).toBe(true)
    expect(initialWorkflowDisclosureState(cleanFacts).open).toBe(false)
  })

  it('aggregates phase status copy and run facts from member states', () => {
    const members = [
      { seq: 1, label: 'a', childId: 'c1', status: 'completed' as const },
      { seq: 2, label: 'b', childId: 'c2', status: 'failed' as const },
    ]
    const phase = { key: 'missing', phase: null, members }
    expect(workflowPhaseStatusSummary(members)).toBe('失败 1')
    expect(workflowPhaseStatusSummary([
      { seq: 1, label: 'a', childId: 'c1', status: 'completed' },
      { seq: 2, label: 'b', childId: 'c2', status: 'interrupted' },
    ])).toBe('已完成 1 · 已中断 1')
    expect(workflowPhaseDisclosureFacts(phase)).toEqual({ mode: 'abnormal', activityCount: 2 })
    const facts = workflowPhaseDisclosureFacts(phase)
    expect(workflowRunDisclosureFacts('running', [['missing', facts]])).toEqual({
      mode: 'abnormal',
      activityCount: 2,
    })
    expect(workflowRunTranslate('member.open', { name: 'worker' })).toBe('打开 worker')
  })
})

describe('ChatFlow integration (K9)', () => {
  it('renders a workflow run once and exposes only a live locally available member', () => {
    const events = [
      ev(1, 'turn/start', { turn: 1 }),
      ev(2, 'tool-workflow/run-start', { runId: 'run-1', name: 'audit' }),
      ev(3, 'tool-workflow/agent-start', {
        runId: 'run-1', seq: 1, label: 'first', phase: 'Scan', childId: 'child-1',
      }),
      ev(4, 'tool-workflow/agent-start', {
        runId: 'run-1', seq: 2, label: 'second', childId: 'child-2',
      }),
    ]
    const html = renderChat(events, {
      onOpenWorkflowMember: () => {},
      workflowMemberAvailable: (childId: string) => childId === 'child-1',
    })
    expect(html).toContain('data-workflow-run')
    expect(html).toContain('data-run-status="running"')
    expect(html).toContain('Scan')
    expect(html).toContain('aria-label="打开 first"')
    expect(html).not.toContain('aria-label="打开 second"')
    expect(html).not.toContain('未知 surface 事件')

    const unavailable = renderChat(events, { onOpenWorkflowMember: () => {} })
    expect(unavailable).toContain('data-workflow-run')
    expect(unavailable).not.toContain('aria-label="打开 first"')
  })

  it('keeps a completed run visible as a folded node while its phase body stays hidden', () => {
    const html = renderChat(completeEvents())
    expect(html).toContain('data-workflow-run')
    expect(html).toContain('data-run-status="failed"')
    // failed is abnormal: its failed phase opens, while the clean '' phase stays folded
    expect(html).toContain('second')
    expect(html).not.toContain('first')
    const completed = renderChat([
      ev(1, 'turn/start', { turn: 1 }),
      ev(2, 'tool-workflow/run-start', { runId: 'run-1', name: 'audit' }),
      ev(3, 'tool-workflow/agent-start', {
        runId: 'run-1', seq: 1, label: 'done', childId: 'child-1',
      }),
      ev(4, 'tool-workflow/agent-end', { runId: 'run-1', seq: 1, outcome: 'completed' }),
      ev(5, 'tool-workflow/run-end', { runId: 'run-1', stopReason: 'completed' }),
      ev(6, 'turn/end', { turn: 1, reason: { kind: 'completed' } }),
    ])
    expect(completed).toContain('data-workflow-run')
    expect(completed).toContain('data-run-status="completed"')
    expect(completed).toContain('1 个成员')
    expect(completed).toContain('已完成')
    expect(completed).not.toContain('finished')
  })
})
