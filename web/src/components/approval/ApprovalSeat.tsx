/** The composer approval seat over fr's store-driven cards (the dsh
 * `ui-approval` activation port).
 *
 * One pending delivery renders the dsh `ApprovalPanel` takeover verbatim. A
 * settled `unavailable` delivery renders the fail-closed strip: the answer
 * chain ended without a decision, which the contract makes visible instead of
 * silently dropping the request. Decided deliveries leave the seat, as the
 * dsh panel does. */

import type { ReactNode } from 'react'
import type { ApprovalCardState } from '../../state/app-store.ts'
import type { SessionEventLike } from '../../api/stream.ts'
import { StateDot } from '../ui-primitives/index.ts'
import { ApprovalPanel } from './ApprovalPanel.tsx'
import { commandForCall } from './ApprovalCommand.tsx'
import { approvalT, resolveApprovalReason, type PendingApproval } from './locales.ts'
import css from './ApprovalPanel.module.css'

/** Read a string field from the approval request payload. */
function field(request: Readonly<Record<string, unknown>>, ...names: readonly string[]): string | undefined {
  for (const name of names) {
    const value = request[name]
    if (typeof value === 'string' && value !== '') return value
  }
  return undefined
}

/** Read the localized presentation map (the dsh `displayReason`). */
function displayReasonOf(request: Readonly<Record<string, unknown>>): Readonly<Record<string, string>> | undefined {
  const value = request.displayReason
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return undefined
  const entries = Object.entries(value).filter((entry): entry is [string, string] => typeof entry[1] === 'string')
  return entries.length === 0 ? undefined : Object.fromEntries(entries)
}

/** Promote one store card to the dsh pending shape. */
function pendingOf(
  card: ApprovalCardState,
  onAnswer: (eventId: string, decision: 'allowed-once' | 'rejected') => Promise<void>,
): PendingApproval {
  const toolName = field(card.request, 'tool_name', 'toolName') ?? ''
  const displayReason = displayReasonOf(card.request)
  return {
    key: card.eventId,
    toolName,
    callId: field(card.request, 'call_id', 'callId'),
    reason: field(card.request, 'reason'),
    displayReason,
    answerable: card.settled === undefined,
    answer: (outcome) => onAnswer(card.eventId, outcome),
  }
}

/** The composer seat: the latest pending card, or the fail-closed strip for a
 * delivery whose answer chain ended. */
export function ApprovalSeat(props: {
  readonly cards: readonly ApprovalCardState[]
  readonly onAnswer: (eventId: string, decision: 'allowed-once' | 'rejected') => Promise<void>
  readonly events: readonly SessionEventLike[]
}): ReactNode {
  const pending = [...props.cards].reverse().find((card) => card.settled === undefined)
  if (pending !== undefined) {
    return (
      <ApprovalPanel
        matched={pendingOf(pending, props.onAnswer)}
        renderDetail={(callId) => {
          const command = commandForCall(props.events, callId)
          return command === undefined ? null : <>{command}</>
        }}
        resolveReason={resolveApprovalReason}
        t={approvalT}
      />
    )
  }
  const unavailable = [...props.cards].reverse().find((card) => card.settled === 'unavailable')
  if (unavailable === undefined) return null
  const toolName = field(unavailable.request, 'tool_name', 'toolName') ?? ''
  return (
    <div className={css.root} data-approval-unavailable={unavailable.eventId}>
      <div className={css.card}>
        <div className={css.strip}>
          <StateDot state="error" />
          {`${approvalT('waiting')} · 应答链不可用`}
        </div>
        <div className={css.body} role="status">
          <div className={css.headline}>{approvalT('escalation', { toolName })}</div>
        </div>
      </div>
    </div>
  )
}