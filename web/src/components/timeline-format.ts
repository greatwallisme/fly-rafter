/** Timeline display formatting: whole-second elapsed duration, exact token
 * grouping, and the conversation clock (the dsh `message-chrome.ts` +
 * `token-format.ts` + `formatTime`, ported without the React locale seat — fr
 * fixes zh, so the units and grouping are the constants in `chat-labels.ts`).
 */

import { CHAT_LABELS } from './chat-labels.ts'

/** One numeric value or unit in an elapsed-time label. */
export interface RunDurationPart {
  readonly text: string
  readonly numeric: boolean
}

/**
 * Build elapsed-time fragments for a completed Turn label (the dsh
 * `formatRunDuration`): numbers and localized units in display order without
 * leading zeros; minutes start at 60 seconds, hours at 60 minutes.
 * @param ms - elapsed milliseconds; negatives clamp to zero and fractions floor.
 * @returns numeric/unit fragments ready to style the digits in a code font.
 */
export function formatRunDuration(ms: number): RunDurationPart[] {
  const total = Math.max(0, Math.floor(ms / 1000))
  const hours = Math.floor(total / 3600)
  const minutes = Math.floor(total / 60) % 60
  const seconds = total % 60
  const parts: RunDurationPart[] = []
  if (hours > 0) parts.push({ text: String(hours), numeric: true }, { text: CHAT_LABELS.hourUnit, numeric: false })
  if (total >= 60) parts.push({ text: String(minutes), numeric: true }, { text: CHAT_LABELS.minuteUnit, numeric: false })
  parts.push({ text: String(seconds), numeric: true }, { text: CHAT_LABELS.secondUnit, numeric: false })
  return parts
}

/**
 * Exact integer token count with zh digit grouping (the dsh
 * `formatExactTokens`).
 * @param value - non-negative safe integer token count.
 * @returns an unrounded, comma-grouped display string.
 */
export function formatExactTokens(value: number): string {
  const digits = String(Math.max(0, Math.trunc(value)))
  const groups: string[] = []
  for (let end = digits.length; end > 0; end -= 3) {
    groups.unshift(digits.slice(Math.max(0, end - 3), end))
  }
  return groups.join(CHAT_LABELS.groupSeparator)
}

function pad2(n: number): string {
  return String(n).padStart(2, '0')
}

/**
 * Compact local `HH:mm` timestamp for a message action row (the same-day
 * branch of the dsh `formatMessageClock`; fr's zh timeline uses the bare clock
 * for older rows too — the cross-day template is a shell concern, not a
 * timeline-node one).
 * @param time - Unix epoch ms from the source session event (0/absent → none).
 * @returns `HH:mm`, or an empty string for an absent time.
 */
export function formatMessageClock(time: unknown): string {
  if (typeof time !== 'number' || !Number.isFinite(time) || time <= 0) return ''
  const date = new Date(time)
  return `${pad2(date.getHours())}:${pad2(date.getMinutes())}`
}
