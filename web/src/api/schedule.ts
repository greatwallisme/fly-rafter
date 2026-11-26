/** The schedule api surface (W4-b; appendix v3 §8.5 row 5).
 *
 * The five `@Remote` faces compose the transport `rpc.call('/api', …)`
 * with the dsh `{args}` wrapper; the replies are the domain value shapes
 * (including the `{code}` refusal values — `delete`'s not-found and
 * `history`'s cursor miss are values, not errors). Errors raise
 * `ApiError` verbatim; a failed call never fabricates a catalog row.
 */

import { callApi } from './rpc.ts'
import type { RpcCaller } from '../transport/rpc.ts'

/** One durable reminder record (the dsh `ScheduleRecord` union: the six
 * rule kinds over the canonical stored target). */
export type ScheduleRecord =
  | { readonly id: string, readonly kind: 'after', readonly title: string, readonly prompt: string, readonly afterSeconds: number, readonly scheduledAt: string }
  | { readonly id: string, readonly kind: 'at', readonly title: string, readonly prompt: string, readonly scheduledAt: string }
  | { readonly id: string, readonly kind: 'every', readonly title: string, readonly prompt: string, readonly everySeconds: number, readonly scheduledAt: string }
  | { readonly id: string, readonly kind: 'daily', readonly title: string, readonly prompt: string, readonly time: string, readonly timeZone: string, readonly scheduledAt: string }
  | { readonly id: string, readonly kind: 'weekly', readonly title: string, readonly prompt: string, readonly time: string, readonly timeZone: string, readonly weekdays: readonly number[], readonly scheduledAt: string }
  | { readonly id: string, readonly kind: 'cron', readonly title: string, readonly prompt: string, readonly expression: string, readonly timeZone: string, readonly scheduledAt: string }

/** One durable delivery acknowledgment (dsh `ScheduleDeliveryReceipt`). */
export interface ScheduleDeliveryReceipt {
  readonly scheduledAt: string
  readonly deliveredAt: string
  readonly messageId: string
}

/** One catalog entry (dsh `ScheduleCatalogEntry`): the record plus its
 * binding, its status, and the optional latest receipt. */
export type ScheduleCatalogEntry = ScheduleRecord & {
  readonly sessionId: string
  readonly status: 'active' | 'inactive'
  readonly lastDelivery?: ScheduleDeliveryReceipt
}

/** One saved delivery (dsh `ScheduleDeliveryRecord`; the prompt is
 * optional on legacy receipts). */
export type ScheduleDeliveryRecord = ScheduleDeliveryReceipt & {
  readonly prompt?: string
}

/** The retention bounds echoed with every history page. */
export interface DeliveryRetentionBounds {
  readonly days: number
  readonly records: number
}

/** The newest-first history page (dsh `ScheduleDeliveryHistoryResult`'s
 * success shape). */
export interface ScheduleDeliveryHistoryPage {
  readonly id: string
  readonly records: readonly ScheduleDeliveryRecord[]
  readonly earlierRecordsUnavailable: boolean
  readonly earlierRecordsPruned: boolean
  readonly retention: DeliveryRetentionBounds
  readonly nextBefore?: string
}

/** The history refusal values (dsh `{code}` misses). */
export type ScheduleDeliveryHistoryMiss = {
  readonly id: string
  readonly code: 'schedule_not_found' | 'delivery_cursor_not_found'
}

/** One session's active records (dsh `list`; storage order). */
export async function scheduleList(
  rpc: RpcCaller,
  sessionId: string,
): Promise<readonly ScheduleRecord[]> {
  const value = await callApi<{ records: readonly ScheduleRecord[] }>(
    rpc, 'schedule/list', { sessionId },
  )
  return value.records
}

/** The host catalog (dsh `catalog`; scheduledAt then id order). */
export async function scheduleCatalog(
  rpc: RpcCaller,
): Promise<readonly ScheduleCatalogEntry[]> {
  const value = await callApi<{ entries: readonly ScheduleCatalogEntry[] }>(
    rpc, 'schedule/catalog', {},
  )
  return value.entries
}

/** One task's saved deliveries (dsh `history`; the refusal values
 * return as the miss shape, not a throw). */
export async function scheduleHistory(
  rpc: RpcCaller,
  sessionId: string,
  id: string,
  limit: number,
  before?: string,
): Promise<ScheduleDeliveryHistoryPage | ScheduleDeliveryHistoryMiss> {
  return await callApi<ScheduleDeliveryHistoryPage | ScheduleDeliveryHistoryMiss>(
    rpc,
    'schedule/history',
    { sessionId, id, limit, ...(before === undefined ? {} : { before }) },
  )
}

/** Deletes one task (dsh `delete`; the not-found value returns as the
 * value shape). */
export async function scheduleDelete(
  rpc: RpcCaller,
  sessionId: string,
  id: string,
): Promise<{ readonly id: string, readonly deleted: boolean, readonly code?: string }> {
  return await callApi<{ readonly id: string, readonly deleted: boolean, readonly code?: string }>(
    rpc, 'schedule/delete', { sessionId, id },
  )
}

/** Names one record from its stored title (dsh `taskName`). */
export function scheduleTaskName(record: ScheduleRecord): string {
  return record.title
}

/** Formats the frequency line (dsh `formatScheduleFrequency`; the zh
 * dictionary the sample pins). */
export function formatScheduleFrequency(record: ScheduleRecord): string {
  switch (record.kind) {
    case 'after':
    case 'at':
      return '单次'
    case 'every': {
      const seconds = record.everySeconds
      if (seconds % 86_400 === 0) return `每 ${seconds / 86_400} 天`
      if (seconds % 3_600 === 0) return `每 ${seconds / 3_600} 小时`
      if (seconds % 60 === 0) return `每 ${seconds / 60} 分钟`
      return `每 ${seconds} 秒`
    }
    case 'daily':
      return `每天 ${record.time.replace(/\.\d+$/, '').replace(/:00$/, '')}`
    case 'weekly':
      return `每周${record.weekdays.map(weekdayName).join('、')} ${record.time.replace(/\.\d+$/, '').replace(/:00$/, '')}`
    case 'cron':
      return `cron ${record.expression}`
  }
}

/** One ISO weekday's zh name (Monday 1 through Sunday 7). */
function weekdayName(weekday: number): string {
  const names = ['一', '二', '三', '四', '五', '六', '日']
  return names[weekday - 1] ?? '一'
}

/** Orders overdue records first, future records by ascending target (dsh
 * `orderScheduleRecords`; equal targets keep the input order). */
export function orderScheduleRecords(
  records: readonly ScheduleCatalogEntry[],
  now: number,
): readonly ScheduleCatalogEntry[] {
  return records
    .map((record, index) => ({ record, index }))
    .sort((left, right) => {
      const leftTime = Date.parse(left.record.scheduledAt)
      const rightTime = Date.parse(right.record.scheduledAt)
      const leftOverdue = leftTime <= now
      const rightOverdue = rightTime <= now
      if (leftOverdue !== rightOverdue) return Number(rightOverdue) - Number(leftOverdue)
      return leftTime - rightTime || left.index - right.index
    })
    .map(({ record }) => record)
}

/** Formats one target as the absolute zh stamp (the dsh zh shape: month
 * and day only, the year dropped; `9月19日 15:51`). */
export function formatScheduleAbsolute(scheduledAt: string): string {
  const at = Date.parse(scheduledAt)
  if (Number.isNaN(at)) return scheduledAt
  return new Intl.DateTimeFormat('zh-CN', {
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
    hourCycle: 'h23',
  }).format(at)
}

/** Formats the relative distance (dsh `formatScheduleRelative`'s zh
 * dictionary; the largest natural unit, future vs overdue). */
export function formatScheduleRelative(scheduledAt: string, now: number): string {
  const difference = Date.parse(scheduledAt) - now
  if (difference === 0) return '现在'
  const absoluteSeconds = Math.abs(difference) / 1_000
  const units: readonly { readonly unit: string, readonly seconds: number }[] = [
    { unit: '天', seconds: 86_400 },
    { unit: '小时', seconds: 3_600 },
    { unit: '分钟', seconds: 60 },
    { unit: '秒', seconds: 1 },
  ]
  const selected = units.find((candidate) => absoluteSeconds >= candidate.seconds)
    ?? units[units.length - 1]
  const value = difference > 0
    ? Math.ceil(absoluteSeconds / selected.seconds)
    : Math.floor(absoluteSeconds / selected.seconds)
  return difference > 0
    ? `${value}${selected.unit}后`
    : `已逾期 ${value}${selected.unit}`
}
