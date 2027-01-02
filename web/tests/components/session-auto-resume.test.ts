/** The Session recovery card: the dsh zh copy, the ask/progress/earlier-run
 * sections, the bulk selection hint, failure reason localization, and the
 * empty-view hiding arm. The web toolchain renders through
 * `react-dom/server` (no DOM environment). */

import { describe, expect, it } from 'vitest'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import {
  RecoveryCard,
  recoveryReason,
  recoverySummary,
} from '../../src/components/session-auto-resume/RecoveryCard.tsx'
import { autoResumeT } from '../../src/components/session-auto-resume/locales.ts'
import { setLocale } from '../../src/i18n/locale.ts'
import type {
  SessionAutoResumeDecision,
  SessionAutoResumeItem,
  SessionAutoResumeView,
} from '../../src/api/session-auto-resume.ts'

const accept = async (_decision: SessionAutoResumeDecision): Promise<boolean> => true

function render(view: SessionAutoResumeView | null): string {
  return renderToStaticMarkup(createElement(RecoveryCard, {
    view,
    decide: accept,
    openSession: () => {},
  }))
}

const asked = (count: number): SessionAutoResumeItem[] =>
  Array.from({ length: count }, (_, index) => ({
    sessionId: `s${String(index + 1)}`,
    title: `Session ${String(index + 1)}`,
    status: 'awaiting-decision' as const,
  }))

describe('session recovery card', () => {
  it('translates through the locale seat and switches to English', () => {
    setLocale('en')
    try {
      const html = render({
        previousRun: 'settled',
        selectionLimit: 10,
        items: asked(2),
        earlierRuns: [],
      })
      expect(html).toContain('aria-label="Session recovery"')
      expect(html).toContain('2 sessions were interrupted by a restart')
      expect(html).toContain('Continue selected (2)')
      expect(html).toContain('Don&#x27;t continue')
      expect(recoveryReason({ sessionId: 's1', title: 'A', status: 'failed', errorCode: 'session/agent-busy' }))
        .toBe('The session is busy. Try continuing it later.')
      expect(autoResumeT('status.queued')).toBe('Waiting')
    } finally {
      setLocale('zh')
    }
    expect(render({ previousRun: 'settled', selectionLimit: 10, items: asked(1), earlierRuns: [] }))
      .toContain('1 个会话因重启中断')
  })

  it('renders nothing for an absent or empty view', () => {
    expect(render(null)).toBe('')
    expect(render({ previousRun: 'settled', selectionLimit: 10, items: [], earlierRuns: [] })).toBe('')
  })

  it('asks which interrupted sessions to continue with select-all and bulk arms', () => {
    const html = render({
      previousRun: 'settled',
      selectionLimit: 10,
      items: asked(2),
      earlierRuns: [],
    })
    expect(html).toContain('<section')
    expect(html).toContain('aria-label="会话恢复"')
    expect(html).toContain('2 个会话因重启中断')
    expect(html).toContain('继续时会告知模型发生过重启')
    expect(html).toContain('全选')
    expect(html).toContain('继续所选（2）')
    expect(html).toContain('全部不继续')
    expect(html).toContain('title="Session 1"')
    expect(html).toContain('Session 2')

    const unsettled = render({
      previousRun: 'unsettled',
      selectionLimit: 10,
      items: asked(1),
      earlierRuns: [],
    })
    expect(unsettled).toContain('1 个会话因重启中断')
    expect(unsettled).toContain('上次启动后很快就退出了，因此没有自动继续会话。请选择要继续的会话')
    expect(unsettled).not.toContain('全选')

    const bulk = render({
      previousRun: 'settled',
      selectionLimit: 2,
      items: asked(3),
      earlierRuns: [],
    })
    expect(bulk).toContain('会话较多，只能全部继续或全部不继续')
    expect(bulk).toContain('全部继续')
    expect(bulk).not.toContain('继续所选')
  })

  it('renders progress, localized failures, unflushed notices, and earlier runs', () => {
    const view: SessionAutoResumeView = {
      previousRun: 'settled',
      selectionLimit: 10,
      items: [
        { sessionId: 'a', title: 'Alpha', status: 'resumed' },
        { sessionId: 'b', title: 'Beta', status: 'failed', error: 'busy now', errorCode: 'session/agent-busy' },
        {
          sessionId: 'c',
          title: 'Gamma',
          status: 'resumed',
          error: 'maybe unsaved',
          errorCode: 'SESSION_AUTO_RESUME_UNFLUSHED',
        },
        { sessionId: 'd', status: 'failed', error: 'raw failure' },
        { sessionId: 'e', title: 'Epsilon', status: 'resuming' },
      ],
      earlierRuns: [{
        runId: 'run-1',
        startedAt: 1_700_000_000_000,
        items: [{ sessionId: 'old', title: 'Older', status: 'failed', error: 'held', errorCode: 'session/writer-held' }],
      }],
    }
    const html = render(view)
    expect(html).toContain('正在继续会话 4/5')
    expect(html).toContain('role="progressbar"')
    expect(html).toContain('aria-valuemin="0"')
    expect(html).toContain('aria-valuemax="5"')
    expect(html).toContain('aria-valuenow="4"')
    expect(html).toContain('会话正忙，请稍后再继续')
    expect(html).toContain('继续消息可能未保存')
    expect(html).toContain('无法继续：raw failure')
    expect(html).toContain('未命名会话')
    expect(html).toContain('正在继续')
    expect(html).toContain('另一个应用实例正在使用此会话')
    expect(html).toContain('重启后的恢复')
    expect(html).toContain('Older')
    expect(html).toContain('关闭')
  })

  it('summarizes completed progress and localizes every coded reason', () => {
    expect(recoverySummary([{ sessionId: 'a', status: 'resumed' }])).toBe('已继续 1 个会话')
    expect(recoverySummary([
      { sessionId: 'a', status: 'resumed' },
      { sessionId: 'b', status: 'resumed' },
    ])).toBe('已继续 2 个会话')
    expect(recoverySummary([
      { sessionId: 'a', status: 'resumed' },
      { sessionId: 'b', status: 'failed', error: 'x' },
    ])).toBe('已继续 1/2 个会话，1 个失败')
    expect(recoveryReason({
      sessionId: 'a',
      status: 'failed',
      error: 'busy',
      errorCode: 'session/agent-busy',
    }, autoResumeT)).toBe('会话正忙，请稍后再继续')
    expect(recoveryReason({
      sessionId: 'a',
      status: 'resumed',
      error: 'unsaved',
      errorCode: 'SESSION_AUTO_RESUME_UNFLUSHED',
    }, autoResumeT)).toBe('继续消息可能未保存')
    expect(recoveryReason({
      sessionId: 'a',
      status: 'failed',
      error: 'raw',
    }, autoResumeT)).toBe('无法继续：raw')
    expect(recoveryReason({ sessionId: 'a', status: 'resumed' }, autoResumeT)).toBeUndefined()
  })

  it('interpolates every dictionary placeholder', () => {
    expect(autoResumeT('ask.resume', { count: 3 })).toBe('继续所选（3）')
    expect(autoResumeT('progress.running', { done: 1, total: 4 })).toBe('正在继续会话 1/4')
    expect(autoResumeT('earlier.title', { time: '2030/1/1' })).toBe('2030/1/1 重启后的恢复')
    expect(autoResumeT('session.open', { title: 'T' })).toBe('打开会话：T')
  })
})
