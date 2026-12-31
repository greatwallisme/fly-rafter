import { describe, expect, it } from 'vitest'
import { parseSessionReadFrame, type SessionReadState } from '../../src/api/session-status.ts'
import { completionOf, dotClass, rowStateOf } from '../../src/components/presentation.ts'
import { AppStore } from '../../src/state/app-store.ts'

const record = (overrides: Partial<SessionReadState> = {}): SessionReadState => ({
  sessionId: 's1',
  completedTurn: 2,
  failed: false,
  readTurn: 0,
  manualUnread: false,
  ...overrides,
})

describe('session reading status', () => {
  it('derives unread and failed from the dsh formula', () => {
    expect(completionOf(record(), 's1', undefined)).toEqual({ unread: true, failed: false })
    expect(completionOf(record({ failed: true }), 's1', undefined)).toEqual({ unread: true, failed: true })
    expect(completionOf(record(), 's1', 's1')).toEqual({ unread: false, failed: false })
    expect(completionOf(record({ readTurn: 2 }), 's1', undefined)).toEqual({ unread: false, failed: false })
    expect(completionOf(record({ readTurn: 2, manualUnread: true }), 's1', 's1'))
      .toEqual({ unread: true, failed: false })
  })

  it('prioritizes running over failed and unread over idle', () => {
    expect(rowStateOf({ running: true }, { unread: true, failed: true })).toBe('running')
    expect(rowStateOf({ running: false }, { unread: true, failed: true })).toBe('failed')
    expect(rowStateOf({ running: false }, { unread: true, failed: false })).toBe('completed')
    expect(rowStateOf({ running: false }, { unread: false, failed: false })).toBe('idle')
    expect(dotClass('failed')).toBe('dotFailed')
  })

  it('validates baseline and changed frames', () => {
    expect(parseSessionReadFrame({ type: 'baseline', items: [record()] })).toEqual({
      type: 'baseline',
      items: [record()],
    })
    expect(parseSessionReadFrame({ type: 'changed', state: record({ manualUnread: true }) })).toEqual({
      type: 'changed',
      state: record({ manualUnread: true }),
    })
    expect(() => parseSessionReadFrame({ type: 'changed', state: { sessionId: 's1' } })).toThrow()
    expect(() => parseSessionReadFrame({ type: 'unknown' })).toThrow()
  })

  it('replaces on baseline, accepts changes, disconnects, and updates running rows', () => {
    const store = new AppStore()
    store.replaceReading([record(), record({ sessionId: 's2', completedTurn: 1 })])
    expect(store.getSnapshot().reading.ready).toBe(true)
    expect(Object.keys(store.getSnapshot().reading.items)).toHaveLength(2)
    store.replaceReading([record({ sessionId: 's3', completedTurn: 1 })])
    expect(Object.keys(store.getSnapshot().reading.items)).toEqual(['s3'])
    store.acceptReading(record({ sessionId: 's3', completedTurn: 2, failed: true }))
    expect(store.getSnapshot().reading.items.s3?.failed).toBe(true)
    store.setSessionRows([
      { sessionId: 's3', updatedAt: 1, agentAvailable: true, running: false, blank: false },
      { sessionId: 'child', updatedAt: 1, agentAvailable: true, running: true, blank: false, origin: 'subagent' },
    ])
    store.setRunningStatus('s3', true)
    expect(store.getSnapshot().running.s3).toBe(true)
    expect(store.getSnapshot().sessions.rows[0]?.running).toBe(true)
    store.disconnectReading()
    expect(store.getSnapshot().reading.ready).toBe(false)
  })
})
