/** The schedule client calls: the dsh 0.4 Host-wide Remote payload shapes
 * (bare catalog array, paged list, id-only history, edit delete) and their
 * value/error pass-through. */

import { describe, expect, it } from 'vitest'
import {
  scheduleCatalog,
  scheduleEdit,
  scheduleHistory,
  scheduleList,
  scheduleTargetSessionId,
  type ScheduleCatalogEntry,
} from '../../src/api/schedule.ts'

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

describe('schedule client calls', () => {
  it('reads the bare catalog array and the paged list request', async () => {
    const entries = [{
      id: 'schedule-1',
      kind: 'rrule',
      title: 'T',
      prompt: 'p',
      rrule: 'DTSTART;TZID=Asia/Shanghai:20300101T090000\nRRULE:FREQ=DAILY',
      scheduledAt: '2030-01-01T01:00:00.000Z',
      target: { kind: 'session', sessionId: 's1' },
      involvedSessionIds: ['s1'],
      status: 'active',
    }]
    const rpc = scripted({ ok: true, value: entries })
    expect(await scheduleCatalog(rpc as never)).toEqual(entries)
    expect(rpc.payloads['schedule/catalog']).toEqual({})

    const page = { items: entries, shown: 1, total: 1, limit: 10, offset: 0 }
    const listRpc = scripted({ ok: true, value: page })
    expect(await scheduleList(listRpc as never, { active: true, limit: 10 })).toEqual(page)
    expect(listRpc.payloads['schedule/list']).toEqual({ active: true, limit: 10 })
  })

  it('sends history and edit delete without a Session binding', async () => {
    const historyPage = {
      id: 'schedule-1',
      records: [],
      earlierRecordsUnavailable: false,
      earlierRecordsPruned: false,
      retention: { days: 30, records: 200 },
    }
    const historyRpc = scripted({ ok: true, value: historyPage })
    expect(await scheduleHistory(historyRpc as never, 'schedule-1', 20, 'm4')).toEqual(historyPage)
    expect(historyRpc.payloads['schedule/history']).toEqual({
      id: 'schedule-1',
      limit: 20,
      before: 'm4',
    })

    const editRpc = scripted({ ok: true, value: { id: 'schedule-1', deleted: true } })
    expect(await scheduleEdit(editRpc as never, { id: 'schedule-1', action: 'delete' })).toEqual({
      id: 'schedule-1',
      deleted: true,
    })
    expect(editRpc.payloads['schedule/edit']).toEqual({ id: 'schedule-1', action: 'delete' })
  })

  it('resolves the delivery Session from the target or the latest receipt', () => {
    const base = {
      id: 'schedule-1',
      kind: 'at',
      title: 'T',
      prompt: 'p',
      scheduledAt: '2030-01-01T00:00:00.000Z',
      involvedSessionIds: ['s1'],
      status: 'active',
    } as const
    expect(scheduleTargetSessionId({ ...base, target: { kind: 'session', sessionId: 's1' } } as ScheduleCatalogEntry)).toBe('s1')
    expect(scheduleTargetSessionId({
      ...base,
      target: { kind: 'new', create: {} },
      lastDelivery: {
        scheduledAt: '2030-01-01T00:00:00.000Z',
        deliveredAt: '2030-01-01T00:00:01.000Z',
        messageId: 'm1',
        targetSessionId: 'fresh',
      },
    } as ScheduleCatalogEntry)).toBe('fresh')
    expect(scheduleTargetSessionId({ ...base, target: { kind: 'new', create: {} } } as ScheduleCatalogEntry)).toBeUndefined()
  })
})
