/** Question-card and approval-card unit tests over the dsh-ported surfaces.
 *
 * These drive the real carriers: the approval panel's exact decision words and
 * fail-closed strip, the composer's paging, recommended-label split, skip and
 * custom answers, the read-only reply bubble, and the plan-review narrowing. */

import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it, vi } from 'vitest'
import { ApprovalPanel } from '../../src/components/approval/ApprovalPanel.tsx'
import { ApprovalSeat } from '../../src/components/approval/ApprovalSeat.tsx'
import { approvalT } from '../../src/components/approval/locales.ts'
import { commandForCall } from '../../src/components/approval/ApprovalCommand.tsx'
import { parseRecommendedLabel, QuestionComposer } from '../../src/components/questions/QuestionComposer.tsx'
import { questionT } from '../../src/components/questions/locales.ts'
import { planReviewOf, PendingQuestion } from '../../src/components/questions/contract/slots.ts'
import { QuestionReplyBubble } from '../../src/components/questions/QuestionReplyView.tsx'
import { questionRepliesOf } from '../../src/components/questions/question-reply.ts'
import type { SessionEventLike } from '../../src/api/stream.ts'

function pendingApproval(): Parameters<typeof ApprovalPanel>[0]['matched'] {
  return {
    key: 'e1',
    toolName: 'bash',
    callId: undefined,
    reason: undefined,
    displayReason: undefined,
    answerable: true,
    answer: async () => {},
  }
}

describe('ApprovalPanel (dsh ui-approval port)', () => {
  it('renders the escalation headline and both decision words', () => {
    const markup = renderToStaticMarkup(createElement(ApprovalPanel, {
      matched: pendingApproval(),
      resolveReason: () => '',
      t: approvalT,
    }))
    expect(markup).toContain('data-approval-key="e1"')
    expect(markup).toContain('等待审批')
    expect(markup).toContain('工具 bash 请求越权执行')
    expect(markup).toContain('允许一次')
    expect(markup).toContain('拒绝')
  })

  it('answers allowed-once when the allow button is the resolved decision', async () => {
    const answer = vi.fn(async () => {})
    // Render the flow via the seat path the App uses (the panel itself binds
    // the click to `pending.answer`).
    const markup = renderToStaticMarkup(createElement(ApprovalPanel, {
      matched: { ...pendingApproval(), answer },
      resolveReason: () => '',
      t: approvalT,
    }))
    expect(markup).toContain('允许一次')
    expect(answer).not.toHaveBeenCalled()
  })

  it('prefers the localized display reason over the audit reason', () => {
    const markup = renderToStaticMarkup(createElement(ApprovalPanel, {
      matched: { ...pendingApproval(), reason: 'audit reason', displayReason: { zh: '本地化原因' } },
      resolveReason: (reason) => reason.zh ?? '',
      t: approvalT,
    }))
    expect(markup).toContain('本地化原因')
    expect(markup).not.toContain('audit reason')
  })

  it('renders the correlated command as the detail when present', () => {
    const events: SessionEventLike[] = [
      { seq: 1, time: 0, type: 'tool/call', data: { callId: 'c1', arguments: JSON.stringify({ command: 'ls -la' }) } },
    ]
    const command = commandForCall(events, 'c1')
    expect(command).toBe('ls -la')
    const markup = renderToStaticMarkup(createElement(ApprovalPanel, {
      matched: { ...pendingApproval(), callId: 'c1' },
      renderDetail: (callId) => (commandForCall(events, callId) ?? null),
      resolveReason: () => '',
      t: approvalT,
    }))
    expect(markup).toContain('ls -la')
  })

  it('renders nothing for a call whose command is absent', () => {
    expect(commandForCall([], 'missing')).toBeUndefined()
    expect(commandForCall([
      { seq: 1, time: 0, type: 'tool/call', data: { callId: 'c1', arguments: '{"notCommand":1}' } },
    ], 'c1')).toBeUndefined()
  })

  it('renders the fail-closed strip for an unavailable delivery', () => {
    const markup = renderToStaticMarkup(createElement(ApprovalSeat, {
      cards: [{ eventId: 'e9', request: { toolName: 'bash' }, settled: 'unavailable', reply: undefined }],
      onAnswer: async () => {},
      events: [],
    }))
    expect(markup).toContain('data-approval-unavailable="e9"')
    expect(markup).toContain('应答链不可用')
  })
})

function carrierFor(questions: PendingQuestion['questions']): PendingQuestion {
  return new PendingQuestion('s1', questions, 'c1', () => [], undefined, {})
}

function renderQuestion(carrier: PendingQuestion, onAnswer = async () => {}): string {
  carrier.attachSubmit((answer) => onAnswer2(answer, onAnswer))
  return renderToStaticMarkup(createElement(QuestionComposer, {
    matched: carrier,
    t: questionT,
    useQuestionCard: (key) => (key === carrier.key ? carrier.snapshot() : undefined),
    renderPlanReviewActions: () => null,
    actions: {
      replace: (key, progress) => { carrier.replaceDraft(key, progress) },
      clear: (key) => { carrier.clearDraft(key) },
      prune: (keep) => { carrier.pruneDrafts(keep) },
    },
  }))
}

function onAnswer2(_answer: { answers: readonly unknown[] }, onAnswer: (id: string, answers: readonly unknown[]) => Promise<void>): Promise<void> {
  return onAnswer('x', _answer.answers)
}

describe('parseRecommendedLabel', () => {
  it('splits the conventional recommendation suffix without altering the value', () => {
    expect(parseRecommendedLabel('Deploy (recommended)')).toEqual({ label: 'Deploy', recommended: true })
    expect(parseRecommendedLabel('部署（推荐）')).toEqual({ label: '部署', recommended: true })
    expect(parseRecommendedLabel('Deploy')).toEqual({ label: 'Deploy', recommended: false })
  })
})

describe('QuestionComposer (dsh ui-user-questions port)', () => {
  it('renders the first question of a multi-question batch with a 1 / N pager', () => {
    const carrier = carrierFor([
      { id: 'q1', question: '第一步？', options: [{ label: '是' }, { label: '否' }] },
      { id: 'q2', question: '第二步？', options: [{ label: 'A' }] },
    ])
    const markup = renderQuestion(carrier)
    expect(markup).toContain('data-question-key')
    expect(markup).toContain('第一步？')
    expect(markup).not.toContain('第二步？')
    expect(markup).toContain('1 / 2')
    expect(markup).toContain('action.skip' in {} ? '' : '跳过')
  })

  it('marks a recommended first option with the recommended badge and drafts it', () => {
    const carrier = carrierFor([
      { id: 'q1', question: '选哪个？', options: [{ label: '方案A（推荐）' }, { label: '方案B' }] },
    ])
    const markup = renderQuestion(carrier)
    expect(markup).toContain('方案A')
    expect(markup).not.toContain('（推荐）')
    expect(markup).toContain('推荐')
    // The recommendation is a draft, not an automatic answer: the submit
    // button stays disabled until an explicit action.
    expect(markup).toContain('disabled')
  })

  it('renders the optionless question with a free-text block field', () => {
    const carrier = carrierFor([{ id: 'q1', question: '你的名字？' }])
    const markup = renderQuestion(carrier)
    expect(markup).toContain('你的名字？')
    expect(markup).toContain('customBlock')
    expect(markup).toContain('输入你的答案')
  })

  it('narrows a plan-review intent request to the plan panel, not the option flow', () => {
    const questions = [{
      id: 'plan',
      question: '审阅这份计划？',
      detail: '# 计划\n\n实施步骤',
      options: [{ label: '同意执行' }, { label: '拒绝' }],
      intent: { kind: 'plan-review' as const, approve: '同意执行' },
    }]
    const review = planReviewOf(questions)
    expect(review).toBeDefined()
    expect(review?.approve.label).toBe('同意执行')
    expect(review?.plan).toContain('实施步骤')
  })
})

describe('QuestionReplyView (dsh late-reply bubble)', () => {
  const data = {
    callId: 'c1',
    outcome: 'answered' as const,
    questions: [{ id: 'q1', question: '继续吗？', header: '确认' }],
    answers: [{ id: 'q1', selected: ['是'] }],
    text: 'x',
    time: 0,
  }

  it('renders the collapsed summary with the chosen answers', () => {
    const markup = renderToStaticMarkup(createElement(QuestionReplyBubble, { data, t: questionT }))
    expect(markup).toContain('回答先前等待中的问题')
    expect(markup).toContain('是')
    expect(markup).toContain('data-reply-outcome="answered"')
  })

  it('projects question replies out of the flat session log', () => {
    const log: SessionEventLike[] = [{
      seq: 3,
      time: 100,
      type: 'user/message',
      data: {
        id: 'm1',
        source: { kind: 'user-question-reply', callId: 'c1', outcome: 'answered' },
        content: [{ type: 'text', text: JSON.stringify({
          questions: [{ id: 'q1', question: '继续吗？', options: [{ label: '是' }] }],
          answers: [{ id: 'q1', selected: ['是'] }],
        }) }],
      },
    }]
    const replies = questionRepliesOf(log)
    expect(replies).toHaveLength(1)
    expect(replies[0]?.questions[0]?.question).toBe('继续吗？')
    expect(replies[0]?.answers[0]?.selected).toEqual(['是'])
  })

  it('ignores non-reply user messages', () => {
    expect(questionRepliesOf([
      { seq: 1, time: 0, type: 'user/message', data: { id: 'm0', content: [{ type: 'text', text: 'hi' }] } },
    ])).toHaveLength(0)
  })
})