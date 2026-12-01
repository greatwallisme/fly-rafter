/** Plan artifacts of one turn: the persistent Chat cards and the pending
 * review's sidebar opener (the dsh `ui-plan/src/client/PlanCard.tsx` port).
 *
 * dsh reads submitted plans from the Chat target's per-turn data source; fr
 * derives them from the flat session log: an `exit_plan_mode` tool call whose
 * arguments carry the `plan` markdown. The card opens the logged plan in the
 * right dock's document tab; a review without a logged call opens its
 * temporary document instead (the dsh `reviewPreviewAddress` arm). */

import { useEffect, useState } from 'react'
import { IconChevronRightOutlineRegular } from '../ui-primitives/index.ts'
import { FileTypeIcon } from '../ui-primitives/FileTypeIcon.tsx'
import { extractMarkdownPlainText } from '../ui-primitives/index.ts'
import type { SessionEventLike } from '../../api/stream.ts'
import { planZh, type PlanKey } from './PlanModeControl.tsx'

/** One submitted plan (the dsh `SubmittedPlan`). */
export interface SubmittedPlan {
  /** The logged tool invocation. */
  readonly callId: string
  /** Plain-text first-line title. */
  readonly title: string
  /** The plan markdown body. */
  readonly markdown: string
  /** The turn the call landed in. */
  readonly turn: number
}

/** The `exit_plan_mode` tool name (the dsh `EXIT_TOOL`). */
const EXIT_TOOL = 'exit_plan_mode'

/** Read one tool call's raw arguments as a record. */
function argsOf(raw: unknown): Record<string, unknown> | undefined {
  if (typeof raw === 'string') {
    try {
      const value: unknown = JSON.parse(raw)
      return typeof value === 'object' && value !== null && !Array.isArray(value)
        ? (value as Record<string, unknown>)
        : undefined
    } catch {
      return undefined
    }
  }
  return typeof raw === 'object' && raw !== null && !Array.isArray(raw)
    ? (raw as Record<string, unknown>)
    : undefined
}

/** Derive every submitted plan of a session log (the dsh `SubmittedPlan[]`,
 * in invocation order). Only a call whose arguments carry a non-empty `plan`
 * string is one; the model's heading gate is the backend's. */
export function submittedPlansOf(events: readonly SessionEventLike[]): readonly SubmittedPlan[] {
  const plans: SubmittedPlan[] = []
  let turn = 0
  for (const event of events) {
    if (event.type === 'turn/start') {
      const data = event.data as Record<string, unknown> | undefined
      const value = data?.turn
      if (typeof value === 'number') turn = value
      continue
    }
    if (event.type !== 'tool/call') continue
    const data = event.data as Record<string, unknown> | undefined
    if (data === undefined) continue
    if (String(data.name ?? '') !== EXIT_TOOL) continue
    const callId = typeof data.callId === 'string' ? data.callId : undefined
    const markdown = argsOf(data.arguments)?.plan
    if (callId === undefined || typeof markdown !== 'string' || markdown === '') continue
    plans.push({
      callId,
      title: extractMarkdownPlainText(markdown, { mode: 'first-line' }),
      markdown,
      turn: typeof data.turn === 'number' ? data.turn : turn,
    })
  }
  return plans
}

function planT(key: PlanKey): string {
  return planZh[key]
}

/** Render the completed turn's submitted plans in invocation order. */
export function PlanCards({ plans, openPlan, t = planT }: {
  readonly plans: readonly SubmittedPlan[]
  readonly openPlan: (callId: string) => void
  readonly t?: (key: PlanKey) => string
}): JSX.Element | null {
  if (plans.length === 0) return null
  return (
    <div className="planCards" data-plan-artifacts>
      {plans.map((plan) => (
        <button
          key={plan.callId}
          type="button"
          className="planCard"
          data-plan-card={plan.callId}
          aria-label={`${t('preview.open')}：${plan.title}`}
          onClick={() => { openPlan(plan.callId) }}
        >
          <span className="planCardIcon"><FileTypeIcon path="plan.md" size={20} /></span>
          <span className="planCardDetails">
            <span className="planCardTitle">{plan.title}</span>
            <span className="planCardDescription">{t('preview.document')}</span>
          </span>
          <span className="planCardOpen">打开</span>
        </button>
      ))}
    </div>
  )
}

/** Open a review's plan in the sidebar: a logged call opens the persisted plan;
 * a review without a call opens its temporary document (the dsh
 * `openReview`). `opened` remembers a manual closure across remounts. */
export function usePlanReviewOpen(options: {
  readonly review: { readonly callId?: string; readonly plan: string } | undefined
  readonly requestKey: string
  readonly openPlan: (callId: string) => void
  readonly openTemporary: (document: { title: string; markdown: string }) => void
}): void {
  const review = options.review
  const identity = review === undefined
    ? undefined
    : review.callId === undefined ? `review:${options.requestKey}` : `call:${review.callId}`
  const [opened, setOpened] = useState<Record<string, true>>({})
  const { openPlan, openTemporary } = options
  useEffect(() => {
    if (identity === undefined || review === undefined) return
    if (opened[identity] === true) return
    if (review.callId !== undefined) openPlan(review.callId)
    else openTemporary({ title: extractMarkdownPlainText(review.plan, { mode: 'first-line' }), markdown: review.plan })
    setOpened((current) => ({ ...current, [identity]: true }))
  }, [identity, opened, review, openPlan, openTemporary])
}

/** The manual opener for a pending review (the dsh `PlanReviewOpen` link). */
export function PlanReviewOpen({ onOpen, t = planT }: {
  readonly onOpen: () => void
  readonly t?: (key: PlanKey) => string
}): JSX.Element {
  return (
    <button type="button" className="planReviewLink" title={t('preview.open')} aria-label={t('preview.open')} onClick={onOpen}>
      查看全文
      <IconChevronRightOutlineRegular size={14} />
    </button>
  )
}