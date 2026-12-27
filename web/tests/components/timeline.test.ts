/**
 * Timeline node derivation + rendering (LEDGER E: the 15 conversation node
 * kinds). Each test drives a real event log / stream-frame sequence through
 * `deriveTimeline` and asserts the row kinds + data the renderer consumes, or
 * renders `ChatFlow` and asserts the user-visible structure (the `renderToStatic
 * Markup` discipline: real React output, node-runnable). These bite the
 * "flat 1-event-1-row switch" and "single bubble + no fold" defect classes the
 * Rust contract probes cannot see.
 */

import { describe, expect, it } from 'vitest'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { deriveTimeline } from '../../src/components/timeline.ts'
import { turnDeliverablesOf } from '../../src/api/deliverables.ts'
import { ChatFlow } from '../../src/components/ChatFlow.tsx'
import type { AssistantStreamFrame, SessionEventLike } from '../../src/api/stream.ts'

/** One durable event with a payload (`data`). */
function ev(seq: number, type: string, data: Record<string, unknown> = {}, time = seq * 1000): SessionEventLike {
  return { seq, time, type, data }
}

/** The node kinds in order. */
function kinds(events: readonly SessionEventLike[], frames: readonly AssistantStreamFrame[] = []): string[] {
  return deriveTimeline(events, frames).map((row) => row.node.kind)
}

/** Render the flow over one event log. */
function render(events: readonly SessionEventLike[], frames: readonly AssistantStreamFrame[] = [], extra: Record<string, unknown> = {}): string {
  return renderToStaticMarkup(createElement(ChatFlow, {
    sessionId: 's1',
    timeline: { events, cursor: 0, hasMore: false, assistant: frames, terminal: undefined },
    ...extra,
  }))
}

describe('user / steering / context / turn-trigger classification', () => {
  it('a plain user message is a user row', () => {
    const events = [ev(0, 'user/message', { id: 'm1', source: { kind: 'user' }, content: [{ type: 'text', text: 'hi' }] })]
    expect(kinds(events)).toEqual(['user'])
  })

  it('a user message claimed for a running step is steering, not user', () => {
    // The inbox splice claims m1 (removedCount 1); its later user/message is
    // then a mid-turn steering admission (the dsh inbox classification).
    const events = [
      ev(0, 'agent/inbox/spliced', { target: 'next-step', start: 0, inserted: [{ id: 'm1', source: { kind: 'user' } }] }),
      ev(1, 'agent/inbox/spliced', { target: 'next-step', start: 0, removedCount: 1, inserted: [] }),
      ev(2, 'user/message', { id: 'm1', source: { kind: 'user' }, content: [{ type: 'text', text: 'steer now' }] }),
    ]
    expect(kinds(events)).toEqual(['steering'])
  })

  it('an unclaimed non-human injection is context; a claimed waking one is a trigger', () => {
    const context = [
      ev(0, 'user/message', { id: 'c1', source: { kind: 'runtime-context' }, content: [{ type: 'text', text: 'ctx' }] }),
    ]
    expect(kinds(context)).toEqual(['context'])
    // A next-turn claim wakes a trigger: the batch is inserted, then removed
    // (claimed) before its committed user/message follows.
    const trigger = [
      ev(0, 'agent/inbox/spliced', { target: 'next-turn', start: 0, inserted: [{ id: 'w1', source: { kind: 'schedule' } }] }),
      ev(1, 'agent/inbox/spliced', { target: 'next-turn', start: 0, removedCount: 1, inserted: [] }),
      ev(2, 'user/message', { id: 'w1', source: { kind: 'schedule' }, content: [{ type: 'text', text: 'run' }] }),
    ]
    expect(kinds(trigger)).toEqual(['turn-trigger'])
  })

  it('a human prompt claimed from next-turn is a plain user, not steering', () => {
    // The ordinary opening prompt: inserted then claimed from next-turn. A
    // next-turn claim never produces steering (only a next-step claim does).
    const events = [
      ev(0, 'agent/inbox/spliced', { target: 'next-turn', start: 0, inserted: [{ id: 'm1', source: { kind: 'user' } }] }),
      ev(1, 'agent/inbox/spliced', { target: 'next-turn', start: 0, removedCount: 1, inserted: [] }),
      ev(2, 'user/message', { id: 'm1', source: { kind: 'user' }, content: [{ type: 'text', text: 'opening prompt' }] }),
    ]
    expect(kinds(events)).toEqual(['user'])
  })

  it('renders the steering bubble distinctly and the source-specific trigger title', () => {
    const events = [
      ev(0, 'agent/inbox/spliced', { target: 'next-turn', start: 0, inserted: [{ id: 'w1', source: { kind: 'goal' } }] }),
      ev(1, 'agent/inbox/spliced', { target: 'next-turn', start: 0, removedCount: 1, inserted: [] }),
      ev(2, 'user/message', { id: 'w1', source: { kind: 'goal' }, content: [{ type: 'text', text: 'goal body' }] }),
    ]
    const markup = render(events)
    expect(markup).toContain('data-turn-trigger')
    expect(markup).toContain('继续执行目标')
  })
})

describe('assistant steps, streaming, and the turn-process fold', () => {
  const turn = [
    ev(0, 'turn/start', { turn: 1 }, 1000),
    ev(1, 'system/message', { turn: 1, step: 1, message: { role: 'system', content: [{ type: 'text', text: 'SYS PROMPT' }] } }),
    ev(2, 'user/message', { id: 'm1', source: { kind: 'user' }, content: [{ type: 'text', text: 'do it' }] }),
    ev(3, 'assistant/message', {
      turn: 1, step: 1, usage: { inputTokens: 10, outputTokens: 5 },
      message: { id: 'a1', role: 'assistant', content: [{ type: 'reasoning', text: 'thinking hard' }, { type: 'tool-call', id: 't1', name: 'bash', arguments: '{}' }] },
    }),
    ev(4, 'tool/call', { turn: 1, step: 1, callId: 't1', name: 'bash', arguments: '{"command":"ls"}' }),
    ev(5, 'assistant/message', { turn: 1, step: 2, message: { id: 'a2', role: 'assistant', content: [{ type: 'text', text: 'final answer' }] } }),
    ev(6, 'turn/end', { turn: 1, reason: { kind: 'completed' } }, 4000),
  ]

  it('derives system-prompt, user, the controller above its process members, then the answer', () => {
    expect(kinds(turn)).toEqual([
      'system-prompt',
      'user',
      'turn-process', // the "Completed in" control sits above the folded work
      'assistant-step', // step 1: reasoning + tool-call (process)
      'tool',
      'assistant-step', // step 2: the final answer
      'turn-tail',
    ])
  })

  it('collapsed: hides reasoning + tool, shows the turn-process control and the answer', () => {
    const markup = render(turn)
    expect(markup).toContain('turnProcessControl')
    expect(markup).toContain('已完成') // turnProcessWorked (duration suppressed? no: took)
    expect(markup).toContain('do it')
    expect(markup).toContain('final answer')
    // The process rows are folded away in the default collapsed state.
    expect(markup).not.toContain('reasoningRoot')
    expect(markup).not.toContain('toolRoot')
    // The usage the answer carried is surfaced (step-1 usage is process; step-2
    // answer carries none here, so the pill is absent — assert the answer text).
    expect(markup).toContain('turnTail')
  })

  it('the usage pill aggregates every step of the turn, not just the answer', () => {
    const withUsage = [
      ...turn.slice(0, 5),
      // step 2 (answer) carries usage 7+5; step 1 carried 10+5 (divisible).
      ev(5, 'assistant/message', {
        turn: 1, step: 2, usage: { inputTokens: 7, outputTokens: 5 },
        message: { id: 'a2', role: 'assistant', content: [{ type: 'text', text: 'final answer' }] },
      }),
      ev(6, 'turn/end', { turn: 1, reason: { kind: 'completed' } }, 4000),
    ]
    const tail = deriveTimeline(withUsage, []).find((row) => row.node.kind === 'turn-tail')
    expect(tail).toBeDefined()
    if (tail?.node.kind === 'turn-tail') {
      // step 1 (10 in + 5 out) + step 2 (7 in + 5 out) = 27 total.
      expect(tail.node.usage?.totalTokens).toBe(27)
    }
    const markup = render(withUsage)
    expect(markup).toContain('turnUsagePill')
    expect(markup).toContain('用量')
  })

  it('folds the final answer outside the process: it is not a collapsible member', () => {
    const rows = deriveTimeline(turn, [])
    const answer = rows.find((row) => row.node.kind === 'assistant-step'
      && row.node.blocks.some((block) => block.kind === 'text'))
    expect(answer?.fold).toBe('none')
    const reasoningStep = rows.find((row) => row.node.kind === 'assistant-step' && row.fold === 'process')
    expect(reasoningStep).toBeDefined()
  })

  it('a live stream renders a running assistant step until its settled message arrives', () => {
    const frames: AssistantStreamFrame[] = [
      { type: 'start', attemptId: 's1:1', revision: 1, turn: 2, step: 1, startedAfterSeq: 10, time: 100 },
      { type: 'chunk', attemptId: 's1:1', revision: 2, index: 0, time: 110, chunk: { type: 'text-delta', index: 0, text: 'streaming ' } },
      { type: 'chunk', attemptId: 's1:1', revision: 3, index: 1, time: 120, chunk: { type: 'text-delta', index: 0, text: 'words' } },
    ]
    const events = [ev(0, 'turn/start', { turn: 2 }, 50)]
    const rows = deriveTimeline(events, frames)
    const live = rows.find((row) => row.node.kind === 'assistant-step')
    expect(live?.node.kind).toBe('assistant-step')
    if (live?.node.kind === 'assistant-step') {
      expect(live.node.streaming).toBe(true)
      const text = live.node.blocks.flatMap((block) => block.kind === 'text' ? [block.text] : []).join('')
      expect(text).toBe('streaming words')
    }
  })

  it('the settled message for the same step replaces the live stream', () => {
    const frames: AssistantStreamFrame[] = [
      { type: 'start', attemptId: 's1:1', revision: 1, turn: 2, step: 1, startedAfterSeq: 0, time: 100 },
      { type: 'chunk', attemptId: 's1:1', revision: 2, index: 0, time: 110, chunk: { type: 'text-delta', index: 0, text: 'partial' } },
    ]
    const events = [
      ev(0, 'turn/start', { turn: 2 }),
      ev(1, 'assistant/message', { turn: 2, step: 1, message: { id: 'a', content: [{ type: 'text', text: 'settled' }] } }),
    ]
    const rows = deriveTimeline(events, frames)
    const steps = rows.filter((row) => row.node.kind === 'assistant-step')
    expect(steps).toHaveLength(1)
    if (steps[0]?.node.kind === 'assistant-step') expect(steps[0].node.streaming).toBe(false)
  })
})

describe('turn-error / turn-max-tokens / stopped turns', () => {
  it('a completed turn renders no error row and a duration', () => {
    const events = [
      ev(0, 'turn/start', { turn: 1 }, 1000),
      ev(1, 'tool/call', { turn: 1, step: 1, callId: 't1', name: 'bash', arguments: '{}' }),
      ev(2, 'assistant/message', { turn: 1, step: 2, message: { content: [{ type: 'text', text: 'ok' }] } }),
      ev(3, 'turn/end', { turn: 1, reason: { kind: 'completed' } }, 5000),
    ]
    const rowKinds = kinds(events)
    expect(rowKinds).not.toContain('turn-error')
    const process = deriveTimeline(events, []).find((row) => row.node.kind === 'turn-process')
    if (process?.node.kind === 'turn-process') {
      expect(process.node.elapsedMs).toBe(4000)
      // A turn with foldable process content is collapseable.
      expect(process.node.collapseable).toBe(true)
    }
  })

  it('a turn whose only step is the answer has nothing to collapse', () => {
    const events = [
      ev(0, 'turn/start', { turn: 1 }, 1000),
      ev(1, 'assistant/message', { turn: 1, step: 1, message: { content: [{ type: 'text', text: 'ok' }] } }),
      ev(2, 'turn/end', { turn: 1, reason: { kind: 'completed' } }, 5000),
    ]
    const process = deriveTimeline(events, []).find((row) => row.node.kind === 'turn-process')
    if (process?.node.kind === 'turn-process') expect(process.node.collapseable).toBe(false)
  })

  it('an error turn-end renders a turn-error row with its code, not folded', () => {
    const events = [
      ev(0, 'turn/start', { turn: 1 }),
      ev(1, 'turn/end', { turn: 1, reason: { kind: 'error', error: { message: 'boom failed', code: 'AUTH' } } }),
    ]
    const rows = deriveTimeline(events, [])
    const error = rows.find((row) => row.node.kind === 'turn-error')
    expect(error).toBeDefined()
    if (error?.node.kind === 'turn-error') {
      expect(error.node.code).toBe('AUTH')
      expect(error.node.message).toBe('boom failed')
    }
    const markup = render(events)
    expect(markup).toContain('API 密钥无效') // AUTH label
    expect(markup).toContain('AUTH') // code badge
  })

  it('a max-tokens turn-end renders the max-tokens notice and keeps process open', () => {
    const events = [
      ev(0, 'turn/start', { turn: 1 }),
      ev(1, 'assistant/message', { turn: 1, step: 1, message: { content: [{ type: 'text', text: 'truncated' }] } }),
      ev(2, 'turn/end', { turn: 1, reason: { kind: 'max-tokens' } }),
    ]
    expect(kinds(events)).toContain('turn-max-tokens')
    const markup = render(events)
    expect(markup).toContain('已达到输出 token 上限')
    const controller = deriveTimeline(events, []).find((row) => row.node.kind === 'turn-process')
    if (controller?.node.kind === 'turn-process') expect(controller.node.collapseable).toBe(false)
  })

  it('an interrupted turn-end is a stopped state, not a red error, and not collapseable', () => {
    const events = [
      ev(0, 'turn/start', { turn: 1 }),
      ev(1, 'turn/end', { turn: 1, reason: { kind: 'interrupted' } }),
    ]
    const markup = render(events)
    expect(markup).toContain('任务已停止') // taskStopped
    const controller = deriveTimeline(events, []).find((row) => row.node.kind === 'turn-process')
    if (controller?.node.kind === 'turn-process') {
      expect(controller.node.stopped).toBe(true)
      expect(controller.node.collapseable).toBe(false)
    }
  })
})

describe('command / compaction / model-retry / system-prompt / unknown', () => {
  it('a non-compact command run+done folds into one command card with its outcome', () => {
    const events = [
      ev(0, 'command/run', { commandId: 'c1', name: 'status', args: '' }),
      ev(1, 'command/done', { commandId: 'c1', kind: 'success', text: 'permitted' }),
    ]
    const rows = deriveTimeline(events, [])
    expect(rows.filter((row) => row.node.kind === 'command')).toHaveLength(1)
    if (rows[0]?.node.kind === 'command') expect(rows[0].node.outcome).toBe('permitted')
    expect(render(events)).toContain('/status')
  })

  it('the permission command drives no visible Chat row (dsh isVisibleChatNode)', () => {
    const events = [
      ev(0, 'command/run', { commandId: 'p1', name: 'permission', args: 'write' }),
      ev(1, 'command/done', { commandId: 'p1', kind: 'success', text: 'permitted' }),
    ]
    // It stays in the derived rows (the ledger carries it) but the Chat
    // transcript filters it out (D25).
    expect(deriveTimeline(events, []).some((row) => row.node.kind === 'command')).toBe(true)
    expect(render(events)).not.toContain('commandRow')
    expect(render(events)).not.toContain('/permission')
  })

  it('an automatic compaction summary is a compaction marker with shadowed counts', () => {
    const events = [
      ev(0, 'compaction/summary', {
        summary: [{ type: 'text', text: 'compressed text' }],
        shadowedSeqs: [1, 2, 3],
        shadowedTokenCount: 1200,
      }),
    ]
    const rows = deriveTimeline(events, [])
    const marker = rows.find((row) => row.node.kind === 'compaction')
    if (marker?.node.kind === 'compaction') {
      expect(marker.node.shadowedItemCount).toBe(3)
      expect(marker.node.shadowedTokenCount).toBe(1200)
      expect(marker.node.summary).toBe('compressed text')
    }
    expect(render(events)).toContain('已压缩 3 条历史记录')
  })

  it('one compaction lifecycle (start/summary/end) renders a single marker', () => {
    const events = [
      ev(0, 'compaction/start', { compactionId: 'k1' }),
      ev(1, 'compaction/summary', { compactionId: 'k1', summary: [{ type: 'text', text: 'sum' }], shadowedSeqs: [1], shadowedTokenCount: 10 }),
      ev(2, 'compaction/end', { compactionId: 'k1' }),
    ]
    const rows = deriveTimeline(events, [])
    expect(rows.filter((row) => row.node.kind === 'compaction')).toHaveLength(1)
    // No disabled "压缩摘要不可用" duplicates.
    expect(render(events)).not.toContain('压缩摘要不可用')
  })

  it('a manual compaction (with a source command) is a manual-compaction marker', () => {
    const events = [
      ev(0, 'compaction/summary', { sourceCommandId: 'c1', summary: [{ type: 'text', text: 'manual' }] }),
    ]
    expect(kinds(events)).toEqual(['manual-compaction'])
  })

  it('a scheduled model-retry renders the retrying status with the retry count and delay', () => {
    const events = [
      ev(0, 'turn/start', { turn: 1 }),
      ev(1, 'llm/retry', { retryId: 'r1', retry: 1, mode: 'normal', maxRetries: 3, delayMs: 2500, failure: { message: 'rate limited' }, turn: 1 }),
    ]
    const rows = deriveTimeline(events, [])
    const retry = rows.find((row) => row.node.kind === 'model-retry')
    expect(retry).toBeDefined()
    const markup = render(events)
    // A scheduled retry is the "active" state (the dsh `retry.active` label).
    expect(markup).toContain('正在重试模型请求')
    expect(markup).toContain('（1/3）')
    expect(markup).toContain('rate limited')
    expect(markup).toContain('2500ms')
  })

  it('a retry chain that never started is marked cancelled when its turn closes', () => {
    const events = [
      ev(0, 'turn/start', { turn: 1 }),
      ev(1, 'llm/retry', { retryId: 'r1', retry: 1, mode: 'normal', maxRetries: 3, delayMs: 1000, failure: {}, turn: 1 }),
      ev(2, 'turn/end', { turn: 1, reason: { kind: 'completed' } }),
    ]
    const retry = deriveTimeline(events, []).find((row) => row.node.kind === 'model-retry')
    if (retry?.node.kind === 'model-retry') expect(retry.node.retryState).toBe('cancelled')
  })

  it('an llm/retry-started keeps the scheduled attempt delay and failure detail', () => {
    const events = [
      ev(0, 'turn/start', { turn: 1 }),
      ev(1, 'llm/retry', { retryId: 'r1', retry: 1, mode: 'normal', maxRetries: 3, delayMs: 2500, failure: { message: 'rate limited' }, turn: 1, step: 1 }),
      ev(2, 'llm/retry-started', { retryId: 'r1', retry: 1, turn: 1, step: 1 }),
    ]
    const retry = deriveTimeline(events, []).find((row) => row.node.kind === 'model-retry')
    if (retry?.node.kind === 'model-retry') {
      expect(retry.node.retryState).toBe('started')
      // The started event carries no delay/failure; the scheduled values survive.
      expect(retry.node.delayMs).toBe(2500)
      expect(retry.node.failure).toBe('rate limited')
      expect(retry.node.maximum).toBe(3)
    }
  })

  it('a system prompt drives no visible Chat row (dsh isVisibleChatNode)', () => {
    // The system prompt is model-facing: it stays in the durable log and the
    // Trajectory ledger, but the Chat transcript filters it out (the dsh
    // contract/chat-visibility.ts rule). A row that paints here is the six
    // grey-bar injection surface the walkthrough caught (D25).
    const events = [ev(0, 'system/message', { turn: 1, step: 1, message: { role: 'system', content: [{ type: 'text', text: 'FULL SYSTEM PROMPT' }] } })]
    const markup = render(events)
    expect(markup).not.toContain('systemPromptRow')
    expect(markup).not.toContain('系统提示词')
    expect(markup).not.toContain('FULL SYSTEM PROMPT')
  })

  it('an ordinary injected context drives no Chat row; a tool-set change keeps its notice', () => {
    // Ordinary context (runtime snapshot, time snapshot, skill catalog) is
    // model-facing and filtered from the transcript; only a tool-addition /
    // tool-removal context keeps a row (the dsh Tool-update notice).
    const plain = [
      ev(0, 'user/message', { id: 'c1', source: { kind: 'runtime-context' }, content: [{ type: 'text', text: 'RUNTIME SNAPSHOT' }] }),
    ]
    const plainMarkup = render(plain)
    expect(plainMarkup).not.toContain('contextRow')
    expect(plainMarkup).not.toContain('RUNTIME SNAPSHOT')

    const toolChange = [
      ev(0, 'user/message', { id: 'c2', source: { kind: 'skill-catalog' }, content: [{ type: 'tool-addition', toolName: 'write' }] }),
    ]
    const toolMarkup = render(toolChange)
    expect(toolMarkup).toContain('contextRow')
    expect(toolMarkup).toContain('已添加工具：write')
  })

  it('a mixed tool-change context keeps the generic injection title (dsh split)', () => {
    // dsh names the change only when EVERY block is a tool addition/removal; a
    // tool change beside other content stays the generic injected-context row.
    const events = [
      ev(0, 'user/message', { id: 'mc1', source: { kind: 'skill-catalog' }, content: [
        { type: 'tool-addition', toolName: 'write' },
        { type: 'text', text: 'catalog note' },
      ] }),
    ]
    const markup = render(events)
    expect(markup).toContain('contextRow')
    expect(markup).toContain('上下文注入')
    expect(markup).not.toContain('已添加工具：write')
  })

  it('a permission command drives no visible Chat row', () => {
    const events = [ev(0, 'command/run', { commandId: 'p1', name: 'permission', args: 'write' })]
    const markup = render(events)
    expect(markup).not.toContain('commandRow')
    expect(markup).not.toContain('/permission')
  })

  it('an unknown event type renders an explicit unknown-surface row', () => {
    const events = [{ ...ev(0, 'mystery/event', { foo: 'bar' }), surfaceOp: 'append' }]
    expect(kinds(events)).toEqual(['unknown'])
    expect(render(events)).toContain('未知 surface 事件：mystery/event')
  })

  it('log-only approval audit events are quiet, not unknown rows', () => {
    const events = [
      ev(0, 'approval/asked', { id: 'a1', toolName: 'bash', callId: 'c1' }),
      ev(1, 'approval/decided', { id: 'a1', outcome: 'unavailable' }),
    ]
    expect(kinds(events)).toEqual([])
    expect(render(events)).not.toContain('未知 surface 事件')
  })

  it('session config events (sandbox/mode, approval/policy) are quiet, not unknown rows', () => {
    const events = [
      ev(0, 'permission/preset', { preset: 'danger-full-access' }),
      ev(1, 'sandbox/mode', { mode: 'danger-full-access' }),
      ev(2, 'approval/policy', { policy: 'never' }),
    ]
    expect(kinds(events)).toEqual([])
  })

  it('WEB-07: the workspace/changes announce stays out of the rows but feeds the deliverables fold', () => {
    const events = [
      ev(0, 'turn/start', { turn: 1 }),
      ev(1, 'user/message', { id: 'm1', source: { kind: 'user' }, content: [{ type: 'text', text: 'hi' }] }),
      ev(2, 'workspace/changes', { turn: 1 }),
    ]
    // No row carries the internal type name (the unknown card is gone).
    const kindsList = kinds(events)
    expect(kindsList).toEqual(['user'])
    expect(render(events)).not.toContain('workspace/changes')
    expect(render(events)).not.toContain('未知 surface 事件')
    // The deliverables fold consumes the same event from the raw timeline.
    const deliverables = turnDeliverablesOf(events)
    expect(deliverables).toHaveLength(1)
    expect(deliverables[0]?.changesSeq).toBe(2)
  })
})
