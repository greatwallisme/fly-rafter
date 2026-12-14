/** Durable subagent activity projections (dsh SubagentHeaderLineage). */
export interface SubagentTiming {
  readonly settledMs: number
  readonly active?: { readonly since: number, readonly through: number }
  readonly lastTurnCompleted?: boolean
}
export interface SubagentUsage {
  readonly uncachedInputTokens: number
  readonly outputTokens: number
  readonly cacheReadTokens?: number
  readonly cacheWriteTokens?: number
}
export function subagentTimingOf(value: unknown): SubagentTiming | undefined {
  if (typeof value !== 'object' || value === null) return undefined
  const row = value as Record<string, unknown>
  if (typeof row.settledMs !== 'number') return undefined
  const activeValue = row.active
  const active = typeof activeValue === 'object' && activeValue !== null
    && typeof Reflect.get(activeValue, 'since') === 'number'
    && typeof Reflect.get(activeValue, 'through') === 'number'
    ? activeValue as unknown as SubagentTiming['active'] : undefined
  return { settledMs: row.settledMs, active, lastTurnCompleted: row.lastTurnCompleted === true }
}
export function tokenUsageOf(value: unknown): SubagentUsage | undefined {
  if (typeof value !== 'object' || value === null) return undefined
  const row = value as Record<string, unknown>
  const fields = ['uncachedInputTokens', 'outputTokens']
  if (fields.some(key => typeof row[key] !== 'number')) return undefined
  return {
    uncachedInputTokens: row.uncachedInputTokens as number, outputTokens: row.outputTokens as number,
    cacheReadTokens: typeof row.cacheReadTokens === 'number' ? row.cacheReadTokens : undefined,
    cacheWriteTokens: typeof row.cacheWriteTokens === 'number' ? row.cacheWriteTokens : undefined,
  }
}
export function tokenTotal(usage: SubagentUsage | undefined): number | undefined {
  return usage === undefined ? undefined : usage.uncachedInputTokens + usage.outputTokens
    + (usage.cacheReadTokens ?? 0) + (usage.cacheWriteTokens ?? 0)
}
export function formatTokens(value: number): string {
  const scaled = (next: number): string => next >= 100 ? String(Math.round(next)) : String(Math.round(next * 10) / 10)
  if (value < 1_000) return String(value)
  if (value < 1_000_000) return `${scaled(value / 1_000)}K`
  return `${scaled(value / 1_000_000)}M`
}
export function activityDuration(timing: SubagentTiming | undefined, running: boolean, now: number): number | undefined {
  if (timing === undefined) return undefined
  if (timing.active === undefined) return timing.settledMs
  const end = timing.active.through
  void running; void now
  return timing.settledMs + Math.max(0, end - timing.active.since)
}
function parts(ms: number) {
  const secondsTotal = Math.floor(Math.max(0, ms) / 1_000)
  const minutesTotal = Math.floor(secondsTotal / 60)
  const hoursTotal = Math.floor(minutesTotal / 60)
  return { seconds: secondsTotal % 60, minutes: minutesTotal % 60, hours: hoursTotal % 24,
    days: Math.floor(hoursTotal / 24), totalMinutes: minutesTotal, totalHours: hoursTotal }
}
export function formatDuration(ms: number): string {
  const { seconds, minutes, hours, days, totalMinutes, totalHours } = parts(ms)
  if (days >= 365) {
    const years = Math.floor(days / 365); const months = Math.floor((days % 365) / 30)
    return months === 0 ? `约${String(years)}年` : `约${String(years)}年${String(months)}个月`
  }
  if (days >= 30) {
    const months = Math.floor(days / 30); const rest = days % 30
    return rest === 0 ? `约${String(months)}个月` : `约${String(months)}个月${String(rest)}天`
  }
  if (days > 0) return hours === 0 ? `${String(days)}天` : `${String(days)}天${String(hours)}小时`
  if (totalHours > 0) return `${String(totalHours)}小时${String(minutes).padStart(2, '0')}分${String(seconds).padStart(2, '0')}秒`
  if (totalMinutes > 0) return `${String(totalMinutes)}分${String(seconds).padStart(2, '0')}秒`
  return `${String(seconds)}秒`
}
export function formatExactDuration(ms: number): string {
  const { seconds, minutes, hours, days } = parts(ms)
  return days === 0 ? formatDuration(ms)
    : `${String(days)}天${String(hours).padStart(2, '0')}小时${String(minutes).padStart(2, '0')}分${String(seconds).padStart(2, '0')}秒`
}
