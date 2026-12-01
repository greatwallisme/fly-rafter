/** W3-c pins: the projection value store, the plan chip, the goal bar, and
 * the session-export helper (vitest; the web gate owns the TS face).
 *
 * The same no-DOM judgment as the W1-e-3 suite: render assertions run
 * through `react-dom/server` `renderToStaticMarkup`, interaction semantics
 * through the component faces directly.
 */

import { describe, expect, it } from 'vitest'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import {
  downloadSessionExport,
  FORWARDED_EVENT_TABLE,
  ForwardedEventRegistry,
  routeOf,
  EventRoute,
  type GoalViewValue,
} from '../../src/api/index.ts'
import { ProjectionValueStore } from '../../src/state/projections.ts'
import { PlanChip } from '../../src/components/plan/PlanModeControl.tsx'
import { exitPlanModeFace } from '../../src/components/plan/PlanChip.tsx'
import { PlanCards, submittedPlansOf } from '../../src/components/plan/PlanCards.tsx'
import { PlanPreview } from '../../src/components/plan/PlanPreview.tsx'
import { GoalBar, goalActionsFor } from '../../src/components/goal/GoalBar.tsx'

/** One FLAT goal view (the dsh `GoalView`; the `goals.get` wire answer). */
const GOAL: GoalViewValue = {
  id: 'goal-1',
  revision: 2,
  objective: '实现 M5 Web 入口',
  phase: 'active',
  maxGoalRounds: 8,
  roundsStarted: 1,
  createdAt: 10,
  updatedAt: 20,
}

describe('projection value store (the dsh ProjectionValueStore semantics)', () => {
  it('a_sequenced_write_beats_cached_and_a_late_cached_never_regresses', () => {
    const store = new ProjectionValueStore()
    store.applyCached({ plan: { active: true, pending: false } })
    expect(store.get('plan')).toEqual({ active: true, pending: false })
    store.apply('plan', { active: false, pending: false }, 5)
    expect(store.get('plan')).toEqual({ active: false, pending: false })
    // The late cached block (a replayed snapshot) cannot outrank the
    // sequenced row.
    store.applyCached({ plan: { active: true, pending: true } })
    expect(store.get('plan')).toEqual({ active: false, pending: false })
  })

  it('a_lower_or_equal_seq_frame_drops_and_undefined_reads_capability_absent', () => {
    const store = new ProjectionValueStore()
    expect(store.get('goal')).toBeUndefined()
    store.apply('goal', null, 3)
    expect(store.get('goal')).toBeNull()
    store.apply('goal', { id: GOAL.id }, 3)
    expect(store.get('goal')).toBeNull()
    store.apply('goal', { id: GOAL.id }, 2)
    expect(store.get('goal')).toBeNull()
    expect(store.seqOf('goal')).toBe(3)
    expect(store.seqOf('never-seen')).toBeUndefined()
  })

  it('values_snapshot_is_reference_stable_until_a_write', () => {
    const store = new ProjectionValueStore()
    store.apply('plan', { active: false, pending: false }, 1)
    const first = store.values()
    expect(store.values()).toBe(first)
    store.apply('plan', { active: true, pending: false }, 2)
    expect(store.values()).not.toBe(first)
    expect(store.values().plan).toEqual({ active: true, pending: false })
  })

  it('subscribe_fires_on_change_and_the_disposer_stops_it', () => {
    const store = new ProjectionValueStore()
    let fired = 0
    const dispose = store.subscribe(() => { fired += 1 })
    store.apply('plan', { active: true, pending: false }, 1)
    expect(fired).toBe(1)
    // A stale frame notifies nothing (no row change).
    store.apply('plan', { active: false, pending: false }, 0)
    expect(fired).toBe(1)
    dispose()
    store.apply('plan', { active: false, pending: false }, 9)
    expect(fired).toBe(1)
  })
})

describe('plan chip (the dsh PlanModeControl)', () => {
  it('renders_only_while_the_effective_target_is_plan_mode', () => {
    const exit = (): Promise<string | null> => Promise.resolve(null)
    expect(renderToStaticMarkup(createElement(PlanChip, { plan: undefined, exitPlanMode: exit }))).toBe('')
    expect(renderToStaticMarkup(createElement(PlanChip, { plan: { active: false, pending: false }, exitPlanMode: exit }))).toBe('')
    const on = renderToStaticMarkup(createElement(PlanChip, { plan: { active: true, pending: false }, exitPlanMode: exit }))
    expect(on).toContain('计划')
    expect(on).toContain('计划模式已开启')
    // A pending off-selection targets plan mode (`pending ? !active : active`).
    expect(renderToStaticMarkup(createElement(PlanChip, { plan: { active: false, pending: true }, exitPlanMode: exit }))).toContain('计划模式已开启')
    // A pending on-selection targets default mode: no chip.
    expect(renderToStaticMarkup(createElement(PlanChip, { plan: { active: true, pending: true }, exitPlanMode: exit }))).toBe('')
  })

  it('exit_face_runs_the_command_and_classifies_the_outcomes', async () => {
    // The face is the component's click semantics minus the DOM: assert the
    // classified outcomes directly.
    const execute = async (line: string): Promise<unknown> => {
      if (line === '/plan off') return { commandId: 'c1', result: { kind: 'success' } }
      return null
    }
    const interactions = {
      commandsExecute: (args: { line: string }) => execute(args.line),
      goalsGet: () => Promise.resolve({ goal: null }),
      goalsEdit: () => Promise.resolve({ goal: GOAL }),
      goalsPause: () => Promise.resolve({ goal: GOAL }),
      goalsResume: () => Promise.resolve({ goal: GOAL }),
      goalsClear: () => Promise.resolve({}),
    }
    // A matched execution answers null (no failure line).
    await expect(exitPlanModeFace(interactions, 's1')()).resolves.toBeNull()
    // An unmatched line (null answer) classifies as the unknown-command line.
    const unmatched = {
      ...interactions,
      commandsExecute: () => Promise.resolve(null),
    }
    await expect(exitPlanModeFace(unmatched, 's1')()).resolves.toBe('unknown command: /plan off')
    // A refused execution presents the failure line.
    const refused = {
      ...interactions,
      commandsExecute: () => Promise.reject(new Error('session busy')),
    }
    await expect(exitPlanModeFace(refused, 's1')()).resolves.toBe('session busy')
  })
})

describe('goal bar (the dsh GoalBar port)', () => {
  const interactions = {
    commandsExecute: () => Promise.resolve(null),
    goalsGet: () => Promise.resolve({ goal: null }),
    goalsEdit: (args: { request: { objective: string } }) => {
      return Promise.resolve({
        goal: { ...GOAL, objective: args.request.objective, revision: GOAL.revision + 1 },
      })
    },
    goalsPause: () => Promise.resolve({ goal: { ...GOAL, revision: GOAL.revision + 1 } }),
    goalsResume: () => Promise.resolve({ goal: { ...GOAL, revision: GOAL.revision + 1 } }),
    goalsClear: () => Promise.resolve({}),
  }

  const actions = (onRefresh: (goal: GoalViewValue | null) => void) => goalActionsFor(interactions, 's1', GOAL, onRefresh)

  it('complete_and_absent_goals_render_nothing', () => {
    const noop = (): void => {}
    expect(renderToStaticMarkup(createElement(GoalBar, { goal: undefined, ...actions(noop) }))).toBe('')
    expect(renderToStaticMarkup(createElement(GoalBar, { goal: null, ...actions(noop) }))).toBe('')
    const complete: GoalViewValue = { ...GOAL, phase: 'complete' }
    expect(renderToStaticMarkup(createElement(GoalBar, { goal: complete, ...actions(noop) }))).toBe('')
  })

  it('armed_shows_pause_disarmed_shows_resume', () => {
    const noop = (): void => {}
    const armed = renderToStaticMarkup(createElement(GoalBar, { goal: GOAL, activation: 'armed', ...actions(noop) }))
    expect(armed).toContain('data-goal-bar')
    expect(armed).toContain('实现 M5 Web 入口')
    expect(armed).toContain('进行中的目标')
    expect(armed).toContain('暂停目标')
    expect(armed).not.toContain('恢复目标')
    const disarmed = renderToStaticMarkup(createElement(GoalBar, { goal: GOAL, activation: 'disarmed', ...actions(noop) }))
    expect(disarmed).toContain('恢复目标')
    expect(disarmed).not.toContain('暂停目标')
    const paused: GoalViewValue = { ...GOAL, phase: 'paused' }
    const pausedBar = renderToStaticMarkup(createElement(GoalBar, { goal: paused, ...actions(noop) }))
    expect(pausedBar).toContain('已暂停的目标')
    expect(pausedBar).toContain('恢复目标')
  })

  it('the_blocked_phase_surfaces_the_block_reason_as_the_title', () => {
    const blocked: GoalViewValue = {
      ...GOAL,
      phase: 'blocked',
      blockedReason: { code: 'policy', message: '等待审批' },
    }
    const markup = renderToStaticMarkup(createElement(GoalBar, { goal: blocked, ...actions(() => {}) }))
    expect(markup).toContain('受阻的目标')
    expect(markup).toContain('title="等待审批"')
  })

  it('a_mutation_reply_refreshes_the_durable_value', async () => {
    const refreshed: (GoalViewValue | null)[] = []
    const bound = actions((goal) => { refreshed.push(goal) })
    const result = await bound.onPause()
    expect(result.ok).toBe(true)
    expect(refreshed[0]?.revision).toBe(GOAL.revision + 1)
  })

  it('a_failed_mutation_reports_the_inline_error', async () => {
    const failing = {
      ...interactions,
      goalsPause: () => Promise.reject(Object.assign(new Error('revision conflict'), { code: 'goals/conflict' })),
    }
    const bound = goalActionsFor(failing, 's1', GOAL, () => {})
    const result = await bound.onPause()
    expect(result.ok).toBe(false)
    expect(result.error?.code).toBe('goals/conflict')
    expect(result.error?.message).toBe('revision conflict')
  })
})

describe('session export helper (the W1-d route consumption)', () => {
  it('saves_the_zip_and_rides_same_origin_credentials', async () => {
    const calls: { url: string, init: { credentials?: string } }[] = []
    const blob = new Blob([new Uint8Array([1, 2, 3])], { type: 'application/zip' })
    const outcome = await downloadSessionExport('s1', (async (url: string | URL | Request, init?: RequestInit) => {
      calls.push({ url: String(url), init: { credentials: init?.credentials as string | undefined } })
      return new Response(blob, {
        status: 200,
        headers: { 'content-disposition': "attachment; filename=\"session-1.zip\"" },
      })
    }) as typeof fetch)
    expect(outcome.kind).toBe('saved')
    expect(outcome.kind === 'saved' && outcome.filename).toBe('session-1.zip')
    expect(outcome.kind === 'saved' && outcome.blob.size).toBe(3)
    expect(calls[0].url).toBe('/api/session.export?sessionId=s1')
    expect(calls[0].init.credentials).toBe('include')
  })

  it('a_non_2xx_fails_with_the_status_and_never_downloads', async () => {
    const outcome = await downloadSessionExport('ghost', (async () => {
      return new Response('not found', {
        status: 404,
      })
    }) as typeof fetch)
    expect(outcome.kind).toBe('failed')
    expect(outcome.kind === 'failed' && outcome.reason).toBe('session.export 404: not found')
    if (outcome.kind === 'saved') {
      expect.unreachable('a 404 never downloads')
    }
  })

  it('a_truncated_body_fails_instead_of_throwing', async () => {
    const outcome = await downloadSessionExport('s1', (async () => {
      // A response whose body stream errors (the proxy-truncation arm):
      // blob() rejects, the helper wraps it as a failed outcome.
      return new Response(new ReadableStream({
        start(controller) {
          controller.error(new Error('network interrupted'))
        },
      }), { status: 200 })
    }) as unknown as typeof fetch)
    expect(outcome.kind).toBe('failed')
    expect(outcome.kind === 'failed' && outcome.reason).toBe('network interrupted')
  })

  it('a_transport_refusal_fails_with_the_message', async () => {
    const outcome = await downloadSessionExport('s1', (async () => {
      throw new Error('socket closed')
    }) as unknown as typeof fetch)
    expect(outcome.kind).toBe('failed')
    expect(outcome.kind === 'failed' && outcome.reason).toBe('socket closed')
  })
})

describe('the goal activation subscription (the registry route)', () => {
  it('routes_the_row_through_the_timeline_sink_and_still_covers_28_names', () => {
    expect(routeOf('goal/activation-changed')).toBe(EventRoute.Timeline)
    expect(FORWARDED_EVENT_TABLE.length).toBe(28)
    const subscribed: string[] = []
    const registry = new ForwardedEventRegistry(
      (event) => { subscribed.push(event); return () => {} },
      () => {}, () => {}, () => {},
    )
    expect(subscribed.filter((event) => event === 'goal/activation-changed')).toHaveLength(1)
    expect(subscribed.length).toBe(13)
    registry.dispose()
  })
})

describe('plan artifacts (K4: submitted plans + right-dock preview)', () => {
  it('derives submitted plans from exit_plan_mode tool calls', () => {
    const events = [
      { seq: 1, time: 0, type: 'turn/start', data: { turn: 1 } },
      { seq: 2, time: 1, type: 'tool/call', data: { callId: 'c1', name: 'exit_plan_mode', turn: 1, arguments: JSON.stringify({ plan: '# 计划标题\n\n第一步\n第二步' }) } },
      { seq: 3, time: 2, type: 'tool/call', data: { callId: 'c2', name: 'bash', arguments: '{}' } },
    ]
    const plans = submittedPlansOf(events)
    expect(plans).toHaveLength(1)
    expect(plans[0].callId).toBe('c1')
    expect(plans[0].title).toBe('计划标题')
    expect(plans[0].turn).toBe(1)
  })

  it('ignores exit_plan_mode calls with no plan body', () => {
    const events = [
      { seq: 1, time: 1, type: 'tool/call', data: { callId: 'c1', name: 'exit_plan_mode', arguments: '{}' } },
    ]
    expect(submittedPlansOf(events)).toHaveLength(0)
  })

  it('renders a plan card that opens the logged plan', () => {
    const opened: string[] = []
    const markup = renderToStaticMarkup(createElement(PlanCards, {
      plans: [{ callId: 'c1', title: '计划标题', markdown: '# 计划标题', turn: 1 }],
      openPlan: (callId) => { opened.push(callId) },
    }))
    expect(markup).toContain('data-plan-card="c1"')
    expect(markup).toContain('计划标题')
    expect(markup).toContain('计划 · Markdown')
  })

  it('renders the plan preview Markdown, or the honest unavailable status', () => {
    const shown = renderToStaticMarkup(createElement(PlanPreview, {
      document: { callId: 'c1', title: '计划标题', markdown: '# 计划标题\n\n正文' },
    }))
    expect(shown).toContain('data-plan-preview="c1"')
    expect(shown).toContain('正文')
    const missing = renderToStaticMarkup(createElement(PlanPreview, { document: undefined }))
    expect(missing).toContain('计划预览不可用')
  })
})
