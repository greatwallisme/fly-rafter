/** Window-scoped fold + duration/cache formatters for the session-stat pills
 * (the dsh `ui-chat/src/client/chat/StatsPills.tsx` `deriveStats`/`formatDuration`
 * extracted here so the pill component stays focused and the fold is unit
 * testable). Every figure mirrors the `sessionStats` projection's field names
 * exactly, so the projection value and the fold swap wholesale. */

import type { StatTranslate } from './token-format.ts'

export interface WindowStats {
  turns: number
  steps: number
  /** Summed request wall time (step/start → assistant/message); 0 when no node carries timing. */
  llmMs: number
  /** Summed tool wall time (tool/call → tool/result); 0 when no pair is in-window. */
  toolMs: number
  /** Summed first-token latency over `ttftSteps`; 0 when no step records it. */
  ttftMs: number
  /** Steps carrying a recorded TTFT. */
  ttftSteps: number
  /** Summed decode wall time over steps that also report output tokens. */
  decodeMs: number
  /** Summed output tokens over the same decode-timed steps. */
  decodeTokens: number
}

/** The minimal timeline row shape the fold reads (the fr `TimelineRow` subset). */
export interface FoldRow {
  readonly kind: string
  readonly turn?: number
  readonly callTime?: number | null
  readonly time?: number
  readonly timing?: { readonly stepStartTime: number | null; readonly completedTime: number } | undefined
  readonly ttftMs?: number | null
  readonly decodeMs?: number | null
  readonly outputTokens?: number | null
}

/** Fold assistant/step and tool-result rows into window-scoped totals (the dsh
 * `deriveStats` fallback for assemblies without the `sessionStats` projection). */
export function deriveStats(rows: readonly FoldRow[]): WindowStats {
  const turns = new Set<number>()
  let steps = 0
  let llmMs = 0
  let toolMs = 0
  let ttftMs = 0
  let ttftSteps = 0
  let decodeMs = 0
  let decodeTokens = 0
  for (const row of rows) {
    if (row.kind === 'tool-result') {
      if (row.callTime !== null && row.callTime !== undefined && row.time !== undefined) {
        toolMs += Math.max(0, row.time - row.callTime)
      }
      continue
    }
    if (row.kind !== 'assistant') continue
    if (row.turn !== undefined) turns.add(row.turn)
    steps += 1
    if (row.timing !== undefined && row.timing.stepStartTime !== null) {
      llmMs += Math.max(0, row.timing.completedTime - row.timing.stepStartTime)
    }
    if (row.ttftMs !== null && row.ttftMs !== undefined) {
      ttftMs += row.ttftMs
      ttftSteps += 1
    }
    if (row.decodeMs !== null && row.decodeMs !== undefined && row.outputTokens !== null && row.outputTokens !== undefined) {
      decodeMs += row.decodeMs
      decodeTokens += row.outputTokens
    }
  }
  return { turns: turns.size, steps, llmMs, toolMs, ttftMs, ttftSteps, decodeMs, decodeTokens }
}

/** Compact duration: 45.2s under a minute, 2m42s from there on. */
export function formatDuration(ms: number, t: StatTranslate): string {
  const s = ms / 1_000
  if (s < 60) return t('duration.compactSeconds', { seconds: Math.round(s * 10) / 10 })
  const whole = Math.round(s)
  return t('duration.compactMinutes', {
    minutes: Math.floor(whole / 60),
    seconds: whole % 60,
  })
}

/** Compact token count: 517 / 12.2K / 517K / 1.2M. */
export function formatTokens(value: number, t: StatTranslate): string {
  const scaled = (candidate: number): string =>
    candidate >= 100 ? String(Math.round(candidate)) : String(Math.round(candidate * 10) / 10)
  if (value < 1_000) return String(value)
  if (value < 1_000_000) return t('number.thousand', { value: scaled(value / 1_000) })
  return t('number.million', { value: scaled(value / 1_000_000) })
}

/** Exact integer token count with locale-owned digit grouping. */
export function formatExactTokens(value: number, t: StatTranslate): string {
  const digits = String(value)
  const groups: string[] = []
  for (let end = digits.length; end > 0; end -= 3) {
    groups.unshift(digits.slice(Math.max(0, end - 3), end))
  }
  return groups.join(t('number.groupSeparator'))
}

/** Format a decode speed as the dsh `formatTokensPerSecond` reading. */
export function formatTokensPerSecond(tps: number): string {
  const clamped = Math.max(0, tps)
  return clamped >= 10 ? String(Math.round(clamped)) : String(Math.round(clamped * 10) / 10)
}