/** The schedule api surface (the dsh 0.4 Host-wide `@Remote` faces).
 *
 * Every helper composes the transport `rpc.call('/api', …)` with the dsh
 * `{args}` wrapper; the replies are the domain value shapes (including
 * `{code}` refusal values — `edit`'s delete miss/conflict and `history`'s
 * cursor miss are values, not errors). Errors raise `ApiError` verbatim;
 * a failed call never fabricates a catalog row.
 */

import { callApi } from './rpc.ts'
import type { RpcCaller } from '../transport/rpc.ts'

/** One durable reminder record (the dsh `ScheduleRecord` union: the
 * current `rrule` kind plus the legacy stored rule kinds). */
export type ScheduleRecord =
  | { readonly id: string, readonly kind: 'after', readonly title: string, readonly prompt: string, readonly afterSeconds: number, readonly scheduledAt: string }
  | { readonly id: string, readonly kind: 'at', readonly title: string, readonly prompt: string, readonly scheduledAt: string }
  | { readonly id: string, readonly kind: 'every', readonly title: string, readonly prompt: string, readonly everySeconds: number, readonly scheduledAt: string }
  | { readonly id: string, readonly kind: 'daily', readonly title: string, readonly prompt: string, readonly time: string, readonly timeZone: string, readonly scheduledAt: string }
  | { readonly id: string, readonly kind: 'weekly', readonly title: string, readonly prompt: string, readonly time: string, readonly timeZone: string, readonly weekdays: readonly number[], readonly scheduledAt: string }
  | { readonly id: string, readonly kind: 'cron', readonly title: string, readonly prompt: string, readonly expression: string, readonly timeZone: string, readonly scheduledAt: string }
  | { readonly id: string, readonly kind: 'rrule', readonly title: string, readonly prompt: string, readonly rrule: string, readonly scheduledAt: string }

/** One durable delivery acknowledgment (dsh `ScheduleDeliveryReceipt`). */
export interface ScheduleDeliveryReceipt {
  readonly scheduledAt: string
  readonly deliveredAt: string
  readonly messageId: string
  readonly targetSessionId: string
}

/** Values used when a target creates a Session (dsh `ScheduleSessionCreateSpec`). */
export interface ScheduleSessionCreateSpec {
  readonly workspaceId?: string
  readonly cwd?: string
  readonly agentPreset?: string
}

/** The stored delivery destination (dsh `ScheduleTarget`). */
export type ScheduleTarget =
  | { readonly kind: 'session', readonly sessionId: string }
  | { readonly kind: 'new_once', readonly sessionId: string, readonly create?: ScheduleSessionCreateSpec }
  | { readonly kind: 'new', readonly create?: ScheduleSessionCreateSpec }

/** One catalog entry (dsh `ScheduleCatalogEntry`): the record plus its
 * delivery target, involved sessions, status, and optional metadata. */
export type ScheduleCatalogEntry = ScheduleRecord & {
  readonly target: ScheduleTarget
  readonly involvedSessionIds: readonly string[]
  readonly status: 'active' | 'paused' | 'ended'
  readonly createdAt?: string
  readonly updatedAt?: string
  readonly executionActive?: true
  readonly deliveryFloorEndsAt?: string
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

/** The Host-wide task list request (dsh `ScheduleListRequest`). */
export interface ScheduleListRequest {
  readonly active?: boolean
  readonly limit?: number
  readonly offset?: number
}

/** One page of the Host-wide task list (dsh `ScheduleListResult`). */
export interface ScheduleListResult {
  readonly items: readonly ScheduleCatalogEntry[]
  readonly shown: number
  readonly total: number
  readonly limit: number
  readonly offset: number
}

/** Fields changed together by one atomic update (dsh `SchedulePatch`). */
export interface SchedulePatch {
  readonly title?: string
  readonly prompt?: string
  readonly timing?: unknown
  readonly target?: unknown
  readonly active?: boolean
}

/** One task edit request (dsh `ScheduleEditRequest`). */
export type ScheduleEditRequest =
  | { readonly id: string, readonly action: 'update', readonly patch: SchedulePatch, readonly expectedUpdatedAt?: string }
  | { readonly id: string, readonly action: 'delete', readonly expectedUpdatedAt?: string }

/** One task edit result (dsh `ScheduleEditResult`): the updated entry, the
 * delete outcome, a lookup miss, or a conflict — never a throw. */
export type ScheduleEditResult =
  | ScheduleCatalogEntry
  | { readonly id: string, readonly deleted: true }
  | { readonly id: string, readonly code: 'schedule_not_found' }
  | { readonly id: string, readonly code: 'schedule_conflict' }

/** Reads one page of Host tasks (dsh `list`; no Session activation). */
export async function scheduleList(
  rpc: RpcCaller,
  request: ScheduleListRequest = {},
): Promise<ScheduleListResult> {
  return await callApi<ScheduleListResult>(rpc, 'schedule/list', { ...request })
}

/** Reads every Host task (dsh `catalog`; a bare entry array). */
export async function scheduleCatalog(
  rpc: RpcCaller,
): Promise<readonly ScheduleCatalogEntry[]> {
  return await callApi<readonly ScheduleCatalogEntry[]>(rpc, 'schedule/catalog', {})
}

/** One task's saved deliveries (dsh `history`; the refusal values
 * return as the miss shape, not a throw). */
export async function scheduleHistory(
  rpc: RpcCaller,
  id: string,
  limit: number,
  before?: string,
): Promise<ScheduleDeliveryHistoryPage | ScheduleDeliveryHistoryMiss> {
  return await callApi<ScheduleDeliveryHistoryPage | ScheduleDeliveryHistoryMiss>(
    rpc,
    'schedule/history',
    { id, limit, ...(before === undefined ? {} : { before }) },
  )
}

/** Updates or deletes one task (dsh `edit`; the delete outcome, lookup
 * miss, and conflict return as value shapes, not throws). */
export async function scheduleEdit(
  rpc: RpcCaller,
  request: ScheduleEditRequest,
): Promise<ScheduleEditResult> {
  return await callApi<ScheduleEditResult>(rpc, 'schedule/edit', { ...request })
}

/** The Session a catalog entry delivers to (dsh `taskSessionId`): the
 * reusable target Session, or the latest per-execution Session for a `new`
 * target. */
export function scheduleTargetSessionId(
  entry: Pick<ScheduleCatalogEntry, 'target' | 'lastDelivery'>,
): string | undefined {
  return entry.target.kind === 'new'
    ? entry.lastDelivery?.targetSessionId
    : entry.target.sessionId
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
    case 'rrule':
      return formatRruleFrequency(record.rrule)
  }
}

/** One RRULE field map parsed from its content line (dsh `ruleFields`). */
function rruleFields(rrule: string): Map<string, string> {
  const line = /^RRULE:(.+)$/m.exec(rrule)?.[1] ?? ''
  const fields = new Map<string, string>()
  for (const field of line.split(';')) {
    const separator = field.indexOf('=')
    if (separator > 0) fields.set(field.slice(0, separator), field.slice(separator + 1))
  }
  return fields
}

/** Formats one stored RRULE record with the zh frequency copy (the guided
 * kinds dsh `hostFrequencyKind` recognizes; everything else is `自定义`). */
function formatRruleFrequency(rrule: string): string {
  const fields = rruleFields(rrule)
  if (fields.has('COUNT') || fields.has('UNTIL') || fields.has('BYSECOND')) return '自定义'
  const interval = fields.get('INTERVAL')
  const every = interval !== undefined && interval !== '1' ? `每 ${interval} ` : '每'
  switch (fields.get('FREQ')) {
    case 'MINUTELY':
      return interval === undefined || interval === '1' ? '每分钟' : `每 ${interval} 分钟`
    case 'HOURLY':
      return interval === undefined || interval === '1' ? '每小时' : `每 ${interval} 小时`
    case 'DAILY':
      return `${every}天`
    case 'WEEKLY':
      return `${every}周`
    case 'MONTHLY':
      return `${every}个月`
    default:
      return '自定义'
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
