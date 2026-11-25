/** The approval and question waterfall cards (W1-e-3; sample QuestionComposer
 * geometry transcribed: `.qcFrame`/`.qcCard`/`.qcEyebrow`/`.qcOption`).
 *
 * The approval card's decision words are the dsh `ApprovalDecision` pair
 * verbatim: `allowed-once` or `rejected`. An aborted delivery (the host
 * cancelled or the answerer was replaced) settles the card to the
 * `unavailable` presentation — the fail-closed contract made visible, never
 * a fabricated success. The question card replies the `answers` array shape
 * the backend `question_reply` claims.
 */

import { useEffect, useState, type JSX } from 'react'
import type { ApprovalCardState, QuestionCardState } from '../state/app-store.ts'

/** One question item of a `user-questions/request` payload. */
interface QuestionItem {
  readonly id: string
  readonly question: string
  readonly options?: readonly { readonly label: string }[]
  readonly multiSelect?: boolean
}

/** Read the question items from one delivery request (absent -> empty). */
function questionItems(request: Readonly<Record<string, unknown>>): readonly QuestionItem[] {
  const questions = request.questions
  if (!Array.isArray(questions)) return []
  return questions.filter((item): item is QuestionItem =>
    typeof item === 'object' && item !== null
    && typeof (item as Record<string, unknown>).id === 'string'
    && typeof (item as Record<string, unknown>).question === 'string')
}

/** The approval card (takeover seat). */
export function ApprovalCard(props: {
  readonly card: ApprovalCardState
  readonly onAnswer: (eventId: string, decision: 'allowed-once' | 'rejected') => void
}): JSX.Element {
  const { card } = props
  const settled = card.settled
  if (settled !== undefined) {
    return (
      <div className="qcFrame" data-settled={settled}>
        <div className="qcCard">
          <div className="qcHeader">
            <div className="qcHeadingBlock">
              <div className="qcEyebrow">审批请求</div>
              <h3 className="qcTitle">
                {settled === 'allowed-once' ? '已允许一次' : settled === 'rejected' ? '已拒绝' : '应答链不可用'}
              </h3>
            </div>
          </div>
        </div>
      </div>
    )
  }
  return (
    <div className="qcFrame">
      <div className="qcCard">
        <div className="qcHeader">
          <div className="qcHeadingBlock">
            <div className="qcEyebrow">审批请求</div>
            <h3 className="qcTitle">允许执行命令？</h3>
            <p className="qcDetail"><code className="qcCode">{String(card.request.tool_name ?? card.request.toolName ?? '')}</code></p>
          </div>
        </div>
        <div className="qcOptions">
          <button
            type="button"
            className="qcOption qcOptionActive"
            data-approval="allow"
            onClick={() => { props.onAnswer(card.eventId, 'allowed-once') }}
          >
            <span className="qcOptionMark qcOptionRadio" />
            <span className="qcOptionMain">
              <span className="qcOptionTitle">允许一次</span>
              <span className="qcOptionDesc">仅本条命令获得 'allowed-once' 授予；无持久 allow-list</span>
            </span>
          </button>
          <button
            type="button"
            className="qcOption"
            data-approval="reject"
            onClick={() => { props.onAnswer(card.eventId, 'rejected') }}
          >
            <span className="qcOptionMark qcOptionRadio" />
            <span className="qcOptionMain">
              <span className="qcOptionTitle">拒绝</span>
              <span className="qcOptionDesc">拒绝本条请求</span>
            </span>
          </button>
        </div>
        <div className="qcFooter">
          <span className="qcProgress">1 / 1</span>
        </div>
      </div>
    </div>
  )
}

/** The question card. */
export function QuestionCard(props: {
  readonly card: QuestionCardState
  readonly onAnswer: (eventId: string, answers: readonly { id: string, selected: string[] }[]) => void
}): JSX.Element {
  const { card } = props
  const items = questionItems(card.request)
  const [selected, setSelected] = useState<Readonly<Record<string, readonly string[]>>>({})
  useEffect(() => {
    setSelected({})
  }, [card.eventId])
  // Every question must have a selection or an explicit skip (`selected: []`
  // is a wire-valid answer for option-less questions — the backend accepts
  // it as an explicit skip).
  const complete = items.length > 0
    && items.every((item) =>
      (selected[item.id]?.length ?? 0) > 0 || (item.options ?? []).length === 0)
  if (card.settled === 'answered') {
    return (
      <div className="qcFrame" data-settled="answered">
        <div className="qcCard">
          <div className="qcHeader">
            <div className="qcHeadingBlock">
              <div className="qcEyebrow">提问</div>
              <h3 className="qcTitle">已回答</h3>
            </div>
          </div>
        </div>
      </div>
    )
  }
  if (card.settled === 'unavailable') {
    return (
      <div className="qcFrame" data-settled="unavailable">
        <div className="qcCard">
          <div className="qcHeader">
            <div className="qcHeadingBlock">
              <div className="qcEyebrow">提问</div>
              <h3 className="qcTitle">应答链不可用</h3>
            </div>
          </div>
        </div>
      </div>
    )
  }
  return (
    <div className="qcFrame">
      <div className="qcCard">
        <div className="qcHeader">
          <div className="qcHeadingBlock">
            <div className="qcEyebrow">提问</div>
            {items.map((item) => (
              <div key={item.id}>
                <h3 className="qcTitle">{item.question}</h3>
                <div className="qcOptions">
                  {(item.options ?? []).map((option) => {
                    const chosen = selected[item.id]?.includes(option.label) ?? false
                    return (
                      <button
                        type="button"
                        key={option.label}
                        className={chosen ? 'qcOption qcOptionActive' : 'qcOption'}
                        onClick={() => {
                          const current = selected[item.id] ?? []
                          if (item.multiSelect === true) {
                            setSelected({
                              ...selected,
                              [item.id]: chosen
                                ? current.filter((label) => label !== option.label)
                                : [...current, option.label],
                            })
                          } else {
                            setSelected({ ...selected, [item.id]: [option.label] })
                          }
                        }}
                      >
                        <span className="qcOptionMark qcOptionRadio" />
                        <span className="qcOptionMain"><span className="qcOptionTitle">{option.label}</span></span>
                      </button>
                    )
                  })}
                </div>
              </div>
            ))}
          </div>
        </div>
        <div className="qcFooter">
          <span className="qcProgress">{`${String(items.filter((item) => (selected[item.id]?.length ?? 0) > 0).length)} / ${String(items.length)}`}</span>
          <div className="qcFooterActions">
            <button
              type="button"
              className="button buttonPrimary qcBtn"
              disabled={!complete}
              onClick={() => {
                props.onAnswer(card.eventId, items.map((item) => ({
                  id: item.id,
                  selected: [...(selected[item.id] ?? [])],
                })))
              }}
            >
              提交
            </button>
          </div>
        </div>
      </div>
    </div>
  )
}
