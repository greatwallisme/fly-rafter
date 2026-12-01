/** The composer question seat over fr's store-driven cards (the dsh
 * `ui-user-questions` activation port).
 *
 * One live card renders the dsh `QuestionComposer` takeover verbatim: the
 * countdown/pause semantics, per-question paging, skip, custom answers and the
 * draft persistence ride the `PendingQuestion` carrier exactly as in dsh. A
 * settled delivery leaves the seat. */

import { useEffect, useMemo, useSyncExternalStore, type ReactNode } from 'react'
import { planReviewOf } from './contract/slots.ts'
import { PlanReviewOpen, usePlanReviewOpen } from '../plan/PlanCards.tsx'
import type { QuestionCardState } from '../../state/app-store.ts'
import { QuestionComposer } from './QuestionComposer.tsx'
import {
  PendingQuestion,
  type QuestionDraftActionFace,
  type QuestionTranslator,
} from './contract/slots.ts'
import type { AskUserQuestionItem } from './contract/types.ts'
import { questionT } from './locales.ts'

/** The answer handler: resolves the delivery with the whole batch. */
export type QuestionAnswerHandler = (
  eventId: string,
  answers: readonly { id: string; selected: string[]; custom?: string }[],
) => Promise<void>

/** Read the request's question batch (the dsh `AskUserQuestionItem[]`). */
function questionsOf(request: Readonly<Record<string, unknown>>): readonly AskUserQuestionItem[] {
  const raw = request.questions
  if (!Array.isArray(raw)) return []
  return raw.flatMap((item): AskUserQuestionItem[] => {
    if (typeof item !== 'object' || item === null) return []
    const row = item as Record<string, unknown>
    if (typeof row.id !== 'string' || typeof row.question !== 'string') return []
    const options = Array.isArray(row.options)
      ? row.options.flatMap((option): { label: string, description?: string }[] => {
        if (typeof option !== 'object' || option === null) return []
        const value = option as Record<string, unknown>
        if (typeof value.label !== 'string') return []
        return [{ label: value.label, ...(typeof value.description === 'string' ? { description: value.description } : {}) }]
      })
      : undefined
    const intent = typeof row.intent === 'object' && row.intent !== null
      ? (row.intent as AskUserQuestionItem['intent'])
      : undefined
    return [{
      id: row.id,
      question: row.question,
      ...(typeof row.detail === 'string' ? { detail: row.detail } : {}),
      ...(typeof row.header === 'string' ? { header: row.header } : {}),
      ...(options === undefined ? {} : { options }),
      ...(row.multiSelect === true ? { multiSelect: true } : {}),
      ...(intent === undefined ? {} : { intent }),
    }]
  })
}

/** The composer question seat. */
export function QuestionSeat(props: {
  readonly cards: readonly QuestionCardState[]
  readonly onAnswer: QuestionAnswerHandler
  /** Open a logged plan in the right dock (the plan-review auto-open). */
  readonly openPlan: (callId: string) => void
  /** Open a temporary review document (a review with no logged call). */
  readonly openTemporaryPlan: (document: { title: string; markdown: string }) => void
}): ReactNode {
  const card = [...props.cards].reverse().find((row) => row.settled === undefined)
  const eventId = card?.eventId
  const questions = useMemo(() => card === undefined ? [] : questionsOf(card.request), [eventId])
  // The pending carrier owns the draft table and publishes on every write, so
  // the composer's subscription re-renders on each selection / keystroke.
  const carrier = useMemo(() => {
    if (eventId === undefined || questions.length === 0) return undefined
    const callId = typeof card?.request.callId === 'string' ? card.request.callId : undefined
    const pending = new PendingQuestion('session', questions, callId, () => [], undefined, {})
    pending.attachSeat({ hide: () => {} })
    return pending
  }, [eventId])
  const actions = useMemo<QuestionDraftActionFace>(() => ({
    replace: (requestKey, progress) => { carrier?.replaceDraft(requestKey, progress) },
    clear: (requestKey) => { carrier?.clearDraft(requestKey) },
    prune: (keep) => { carrier?.pruneDrafts(keep) },
  }), [carrier])
  return carrier === undefined
    ? null
    : <QuestionComposerSeat
        key={carrier.key}
        carrier={carrier}
        actions={actions}
        eventId={eventId}
        onAnswer={props.onAnswer}
        openPlan={props.openPlan}
        openTemporaryPlan={props.openTemporaryPlan}
      />
}

/** The keyed inner seat: `useQuestionCard` is the carrier subscription hook
 * (the dsh framework hook), so a publish re-renders only this composer. */
function QuestionComposerSeat(props: {
  readonly carrier: PendingQuestion
  readonly actions: QuestionDraftActionFace
  readonly onAnswer: QuestionAnswerHandler
  readonly eventId: string | undefined
  readonly openPlan: (callId: string) => void
  readonly openTemporaryPlan: (document: { title: string; markdown: string }) => void
}): ReactNode {
  const snapshot = useSyncExternalStore(props.carrier.subscribe, props.carrier.snapshot)
  const card = props.carrier
  const { eventId, onAnswer } = props
  // The answer path: the store delivery's reply is the one accepted outcome,
  // so the composer's submit settles the same waterfall the store card holds.
  useEffect(() => {
    if (eventId === undefined) return
    card.attachSubmit((answer) => onAnswer(eventId, answer.answers))
  }, [card, eventId, onAnswer])
  const t: QuestionTranslator = questionT
  // A plan-review request opens its plan in the right dock automatically (the
  // dsh `PlanReviewOpen` auto-open arm); the panel's action slot carries the
  // manual opener.
  const review = useMemo(() => planReviewOf(card.questions), [card.questions])
  usePlanReviewOpen({
    review,
    requestKey: card.key,
    openPlan: props.openPlan,
    openTemporary: props.openTemporaryPlan,
  })
  return (
    <QuestionComposer
      matched={card}
      t={t}
      useQuestionCard={(key) => (key === card.key ? snapshot : undefined)}
      renderPlanReviewActions={(current) => (
        <PlanReviewOpen onOpen={() => {
          if (current.callId !== undefined) props.openPlan(current.callId)
          else props.openTemporaryPlan({ title: current.question, markdown: current.plan })
        }} />
      )}
      actions={props.actions}
    />
  )
}