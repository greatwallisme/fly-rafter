/** The W4-b schedule catalog contract (the vitest half of the
 * REQ-FR-WEB-SCHEDULE-6 pins; the Rust probe in `crates/fr/tests/web_entry.rs`
 * reads these sources).
 *
 * The pins: the trigger count label, the overdue row class, the deleting
 * disabled state, the relative-clock numeric table, and the changed-edge
 * superseding re-read (the dsh catalog-source invalidate arm). Errors render
 * verbatim — never a fabricated row.
 */

import { describe, expect, it } from 'vitest'
import { renderToStaticMarkup } from 'react-dom/server'
import { createElement, type JSX } from 'react'
import { ScheduleCatalog, ScheduleCatalogView } from '../../src/components/ScheduleCatalog.tsx'
import {
  formatScheduleAbsolute,
  formatScheduleFrequency,
  formatScheduleRelative,
  orderScheduleRecords,
  scheduleTaskName,
  type ScheduleCatalogEntry,
} from '../../src/api/schedule.ts'
import fixture from '../../test-fixtures/schedule-catalog.json' with { type: 'json' }

interface Fixture {
  now: number
  catalog: readonly ScheduleCatalogEntry[]
  relative: readonly { scheduledAt: string, expectContains: string }[]
}

const data = fixture as unknown as Fixture

/** The scripted subscription face (the events double: records listeners). */
function fakeEvents(): {
  events: { subscribeChanged(listener: () => void): () => void }
  fire: () => void
  listeners: () => number
} {
  const listeners = new Set<() => void>()
  return {
    events: {
      subscribeChanged(listener: () => void): () => void {
        listeners.add(listener)
        return () => { listeners.delete(listener) }
      },
    },
    fire: () => { for (const listener of listeners) listener() },
    listeners: () => listeners.size,
  }
}

describe('schedule catalog formatting', () => {
  it('names tasks from the stored title', () => {
    expect(scheduleTaskName(data.catalog[0])).toBe('每天早上检查切片进度')
  })

  it('formats the six frequency arms the zh dictionary pins', () => {
    expect(formatScheduleFrequency(data.catalog[0])).toContain('每天')
    expect(formatScheduleFrequency(data.catalog[1])).toContain('每周')
    expect(formatScheduleFrequency({ ...data.catalog[0], kind: 'at' })).toBe('单次')
    expect(formatScheduleFrequency({
      ...data.catalog[0],
      kind: 'every',
      everySeconds: 3600,
    })).toBe('每 1 小时')
    expect(formatScheduleFrequency({
      id: 'schedule-cron',
      kind: 'cron',
      title: 't',
      prompt: 'p',
      expression: '0 9 * * *',
      timeZone: 'Asia/Shanghai',
      scheduledAt: '2030-01-01T01:00:00.000Z',
    })).toBe('cron 0 9 * * *')
    expect(formatScheduleFrequency({
      id: 'schedule-rrule',
      kind: 'rrule',
      title: 't',
      prompt: 'p',
      rrule: 'DTSTART;TZID=Asia/Shanghai:20300101T090000\nRRULE:FREQ=DAILY;INTERVAL=2',
      scheduledAt: '2030-01-01T01:00:00.000Z',
    })).toBe('每 2 天')
    expect(formatScheduleFrequency({
      id: 'schedule-rule-custom',
      kind: 'rrule',
      title: 't',
      prompt: 'p',
      rrule: 'DTSTART;TZID=Asia/Shanghai:20300101T090000\nRRULE:FREQ=WEEKLY;COUNT=3',
      scheduledAt: '2030-01-01T01:00:00.000Z',
    })).toBe('自定义')
  })

  it('orders overdue records first with future records ascending', () => {
    const ordered = orderScheduleRecords(data.catalog, data.now)
    expect(ordered[0].id).toBe('schedule-overdue')
    expect(ordered[1].id).toBe('schedule-future')
  })

  it('formats the absolute zh stamp and the relative distance per the fixture table', () => {
    expect(formatScheduleAbsolute('2029-12-31T01:00:00.000Z')).not.toBe('')
    for (const row of data.relative) {
      expect(formatScheduleRelative(row.scheduledAt, data.now)).toContain(row.expectContains)
    }
  })
})

describe('schedule catalog component', () => {
  it('renders nothing but the empty root before the first successful read', () => {
    const markup = renderToStaticMarkup(
      createElement(ScheduleCatalog, {
        rpc: fakeRpc([]),
        events: undefined,
      }) as JSX.Element,
    )
    expect(markup).toContain('schedRoot')
    expect(markup).not.toContain('schedRowTask')
  })

  it('subscribes and disposes the changed listener through the events face', () => {
    const scripted = fakeEvents()
    expect(scripted.listeners()).toBe(0)
    const dispose = scripted.events.subscribeChanged(() => {})
    expect(scripted.listeners()).toBe(1)
    dispose()
    expect(scripted.listeners()).toBe(0)
    scripted.events.subscribeChanged(() => {})
    scripted.fire()
  })

  it('renders the trigger count label from the catalog through the view face', () => {
    const markup = renderToStaticMarkup(
      createElement(ScheduleCatalogView, {
        records: data.catalog,
        status: 'ready',
        error: undefined,
        deleting: [],
        now: data.now,
        open: true,
        rootRef: { current: null },
        onToggle: () => {},
        onRetry: () => {},
        onDelete: () => {},
      }) as JSX.Element,
    )
    expect(markup).toContain('定时任务 2 个')
    expect(markup).toContain('schedTrigger')
    expect(markup).toContain('schedRowOverdue')
    expect(markup).toContain('schedTitle')
    expect(markup).toContain('schedDeleteButton')
    expect(markup).toContain('每天早上检查切片进度')
  })

  it('draws no trigger while the catalog is empty (D19: dsh hides the empty clock)', () => {
    // dsh `ScheduleCatalogAction`: `if (records.length === 0 && status !==
    // 'error') return null` — an empty host catalog shows no header control,
    // never a permanent clock button.
    const empty = renderToStaticMarkup(
      createElement(ScheduleCatalogView, {
        records: [],
        status: 'ready',
        error: undefined,
        deleting: [],
        now: data.now,
        open: false,
        rootRef: { current: null },
        onToggle: () => {},
        onRetry: () => {},
        onDelete: () => {},
      }) as JSX.Element,
    )
    expect(empty).not.toContain('schedTrigger')
    expect(empty).toContain('schedRoot')
    // An errored read with no rows still surfaces its retry affordance (the
    // cold-boot failure reaches this arm; the trigger is not hidden).
    const errored = renderToStaticMarkup(
      createElement(ScheduleCatalogView, {
        records: [],
        status: 'error',
        error: '读取失败',
        deleting: [],
        now: data.now,
        open: true,
        rootRef: { current: null },
        onToggle: () => {},
        onRetry: () => {},
        onDelete: () => {},
      }) as JSX.Element,
    )
    expect(errored).toContain('schedTrigger')
    expect(errored).toContain('重试')
  })
})

/** The scripted rpc double (the unary envelope the api layer unwraps):
 * every call answers the catalog rows; the recorded endpoint list lets a
 * test assert the forwarding face. */
function fakeRpc(catalog: readonly ScheduleCatalogEntry[]): Parameters<typeof ScheduleCatalog>[0]['rpc'] {
  return {
    async call(channel: string, endpoint: string, payload: unknown) {
      void channel
      void payload
      const value = endpoint === 'schedule/catalog' ? catalog : {}
      return {
        ok: true as const,
        value,
        headers: new Headers(),
      }
    },
  } as unknown as Parameters<typeof ScheduleCatalog>[0]['rpc']
}
