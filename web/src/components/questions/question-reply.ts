/** Late-reply conversation node: the steered `user-question-reply` message projected as question and answer pairs. */
import type { SessionEventLike } from '../../api/stream.ts'

/** One asked question as echoed in the reply payload. */
export interface QuestionReplyQuestion {
  readonly id: string
  readonly question: string
  readonly detail?: string
  readonly header?: string
  readonly options?: readonly { readonly label: string; readonly description?: string }[]
  readonly multiSelect?: boolean
}

/** One structured answer as echoed in the reply payload. */
export interface QuestionReplyAnswer {
  readonly id: string
  readonly selected: readonly string[]
  readonly custom?: string
}

/** Presentation data of one late reply. */
export interface QuestionReplyData {
  readonly callId: string
  /** A late answer to the pending questions. */
  readonly outcome: 'answered'
  readonly questions: readonly QuestionReplyQuestion[]
  readonly answers: readonly QuestionReplyAnswer[]
  /** Model-facing text, shown when the payload is unreadable. */
  readonly text: string
  readonly time: number
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

/**
 * Read the question and answer pairs out of the reply text at the conversation boundary.
 * @param text - Model-facing JSON payload of the steered message.
 * @returns The pairs, or empty lists when the payload is unreadable.
 */
export function replyPairsOf(text: string): Pick<QuestionReplyData, 'questions' | 'answers'> {
  let value: unknown
  try {
    value = JSON.parse(text)
  } catch (error) {
    // A reply whose text is not JSON renders as its raw text.
    void error
    return { questions: [], answers: [] }
  }
  if (!isRecord(value) || !Array.isArray(value.questions)) {
    return { questions: [], answers: [] }
  }
  const questions: QuestionReplyQuestion[] = []
  for (const question of value.questions) {
    if (!isRecord(question) || typeof question.id !== 'string' || typeof question.question !== 'string') continue
    questions.push({
      id: question.id,
      question: question.question,
      ...(typeof question.detail === 'string' ? { detail: question.detail } : {}),
      ...(typeof question.header === 'string' ? { header: question.header } : {}),
      ...(Array.isArray(question.options)
        ? { options: question.options.flatMap((option) => {
          if (!isRecord(option) || typeof option.label !== 'string') return []
          return [{ label: option.label, ...(typeof option.description === 'string' ? { description: option.description } : {}) }]
        }) }
        : {}),
      ...(typeof question.multiSelect === 'boolean' ? { multiSelect: question.multiSelect } : {}),
    })
  }
  const answers: QuestionReplyAnswer[] = []
  for (const answer of Array.isArray(value.answers) ? value.answers : []) {
    if (!isRecord(answer) || typeof answer.id !== 'string' || !Array.isArray(answer.selected)) continue
    answers.push({
      id: answer.id,
      selected: answer.selected.filter((item): item is string => typeof item === 'string'),
      ...(typeof answer.custom === 'string' ? { custom: answer.custom } : {}),
    })
  }
  return { questions, answers }
}

/**
 * Answer values of one question in display order: the selected option labels
 * followed by a non-blank custom answer.
 * @param data - Projected reply holding the recorded answers.
 * @param id - Question id to read.
 * @returns The values, empty when the user skipped that question.
 */
export function replyAnswerValues(data: QuestionReplyData, id: string): string[] {
  const answer = data.answers.find(item => item.id === id)
  const custom = answer?.custom?.trim() ?? ''
  return [...(answer?.selected ?? []), ...(custom === '' ? [] : [custom])]
}

/**
 * Clipboard text of one late reply: every question with the answer the user
 * gave, in the layout the open bubble shows, without the options nobody chose.
 * The text does not depend on whether the bubble is open.
 * @param data - Projected reply to copy.
 * @param t - Bound `question` namespace translator owning the answer labels.
 * @returns One block per question, or the model-facing text when the payload was unreadable.
 */
export type QuestionTranslate = (key: string, params?: Readonly<Record<string, string | number>>) => string

export function replyClipboardText(data: QuestionReplyData, t: QuestionTranslate): string {
  if (data.questions.length === 0) return data.text
  return data.questions.map((question) => {
    const values = replyAnswerValues(data, question.id)
    const heading = question.header && question.header !== question.question
      ? `${question.header} — ${question.question}`
      : question.question
    const answer = values.length === 0
      ? t('reply.skipped')
      : `${t('reply.answerLabel')}${values.join(', ')}`
    return `${heading}\n${answer}`
  }).join('\n\n')
}

/** Validate a late reply source at the persisted conversation boundary. */
export function replySource(
  event: SessionEventLike,
): { callId: string; outcome: QuestionReplyData['outcome'] } | null {
  const data = event.data as Record<string, unknown> | undefined
  const source: unknown = data?.source
  return isRecord(source) && source.kind === 'user-question-reply'
    && typeof source.callId === 'string' && source.outcome === 'answered'
    ? { callId: source.callId, outcome: 'answered' }
    : null
}

/** Project every late reply message of one session log (the dsh
 * `questionReplyDefinition` presented on fr's flat timeline). The newest reply
 * settles the earlier question; every reply renders as its own transcript row. */
export function questionRepliesOf(events: readonly SessionEventLike[]): readonly QuestionReplyData[] {
  const replies: QuestionReplyData[] = []
  for (const event of events) {
    if (event.type !== 'user/message') continue
    const source = replySource(event)
    if (source === null) continue
    const data = event.data as Record<string, unknown> | undefined
    const content = Array.isArray(data?.content) ? data.content : []
    const block = content.find((item): item is { type: string, text?: string } =>
      typeof item === 'object' && item !== null && (item as Record<string, unknown>).type === 'text')
    const text = typeof block?.text === 'string' ? block.text : ''
    replies.push({
      callId: source.callId,
      outcome: source.outcome,
      questions: replyPairsOf(text).questions,
      answers: replyPairsOf(text).answers,
      text,
      time: event.time,
    })
  }
  return replies
}
