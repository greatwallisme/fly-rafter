/** The Session auto-resume client calls and view parser (dsh 0.4
 * `sessionAutoResume` namespace). */

import { describe, expect, it } from 'vitest'
import {
  parseSessionAutoResumeView,
  sessionAutoResumeDecide,
  type SessionAutoResumeView,
} from '../../src/api/session-auto-resume.ts'

const view: SessionAutoResumeView = {
  previousRun: 'settled',
  selectionLimit: 10,
  items: [
    { sessionId: 's1', title: 'Draft', status: 'awaiting-decision' },
    { sessionId: 's2', status: 'resumed', error: 'maybe unsaved', errorCode: 'SESSION_AUTO_RESUME_UNFLUSHED' },
  ],
  earlierRuns: [
    {
      runId: 'run-1',
      startedAt: 42,
      items: [{ sessionId: 's0', status: 'failed', error: 'boom', errorCode: 'session/agent-busy' }],
    },
  ],
}

function scripted(result: { ok: boolean, value?: unknown, error?: { code: string, message: string } }) {
  const payloads: Record<string, unknown> = {}
  return {
    payloads,
    async call(_channel: string, endpoint: string, payload: unknown) {
      payloads[endpoint] = (payload as { args?: unknown }).args
      return result
    },
  }
}

describe('session auto-resume client', () => {
  it('validates whole recovery views and rejects malformed frames', () => {
    expect(parseSessionAutoResumeView(view)).toEqual(view)
    const badFrames: unknown[] = [
      null,
      {},
      { ...view, previousRun: 'unknown' },
      { ...view, selectionLimit: -1 },
      { ...view, selectionLimit: 1.5 },
      { ...view, items: 'x' },
      { ...view, items: [{ sessionId: '', status: 'queued' }] },
      { ...view, items: [{ sessionId: 's1', status: 'bogus' }] },
      { ...view, items: [{ sessionId: 's1', status: 'queued', title: 7 }] },
      { ...view, earlierRuns: [{ runId: '', startedAt: 1, items: [] }] },
      { ...view, earlierRuns: [{ runId: 'r', startedAt: 'now', items: [] }] },
      { ...view, earlierRuns: [{ runId: 'r', startedAt: 1, items: [{ sessionId: 's', status: 'queued' }] }] },
    ]
    for (const frame of badFrames) {
      expect(() => parseSessionAutoResumeView(frame)).toThrow()
    }
  })

  it('sends the decision document under the decision argument', async () => {
    const rpc = scripted({ ok: true, value: {} })
    await sessionAutoResumeDecide(rpc as never, {
      resume: ['s1'],
      dismiss: ['s2'],
      acknowledge: ['run-1'],
    })
    expect(rpc.payloads['sessionAutoResume/decide']).toEqual({
      decision: {
        resume: ['s1'],
        dismiss: ['s2'],
        acknowledge: ['run-1'],
      },
    })
  })
})
