/** The message-feedback api surface (W5-e-3; the dsh
 * `@deepseek-ai/dsh-message-feedback` Remote trio).
 *
 * `messageFeedback.list/put/delete` and `sessionFeedback.record` ride the
 * `/api` RPC envelope with the `{args}` wrapper. The domain answers every
 * business refusal on its own ok/failure envelope (`{ok:false, error:{code,…}}`)
 * rather than raising; this module returns those envelopes verbatim so the
 * controller can render the dsh code (or reconcile a `version-conflict` from
 * the `current` item the failure carries) instead of a fabricated state.
 *
 * The `ifVersion` field of a put is the dsh `MessageFeedbackVersion | null`:
 * `null` is the cold-write demand "no item exists yet", a non-empty string is
 * the observed token. The `delete` version is a bare token.
 */

import { callApi } from './rpc.ts'
import type { RpcCaller } from '../transport/rpc.ts'

/** The fixed feedback category taxonomy (the dsh `FeedbackCategory`; the ids
 * are durable log vocabulary and the zh labels are its dictionaries). */
export const FEEDBACK_CATEGORIES = [
  'task-result',
  'instruction-following',
  'product-interaction',
  'service-stability',
  'resource-cost',
  'security-privacy-permission',
  'other',
] as const

/** One category id. */
export type FeedbackCategory = typeof FEEDBACK_CATEGORIES[number]

/** The zh labels, in the taxonomy's declaration order (the dsh dictionary). */
export const FEEDBACK_CATEGORY_LABELS: Readonly<Record<FeedbackCategory, string>> = {
  'task-result': '任务结果',
  'instruction-following': '指令理解与遵循',
  'product-interaction': '产品功能与交互',
  'service-stability': '稳定性和速度',
  'resource-cost': '资源使用与费用',
  'security-privacy-permission': '安全隐私与权限',
  'other': '其他',
}

/** The human's overall judgment of one assistant message. */
export type MessageFeedbackRating = 'positive' | 'negative'

/** One current feedback value (the dsh `MessageFeedbackItem`). */
export interface MessageFeedbackItem {
  readonly messageId: string
  readonly rating: MessageFeedbackRating
  readonly note?: string
  readonly category?: FeedbackCategory
  /** The equality-only compare-and-set token. */
  readonly version: string
  readonly createdAt: number
  readonly updatedAt: number
}

/** One business failure (the dsh `MessageFeedbackFailure` union; the members
 * carry their own diagnostic fields). */
export interface MessageFeedbackError {
  readonly code: string
  /** The transport's own text, present only on a carrier failure (a business
   * failure carries its code plus its own diagnostic fields instead). */
  readonly message?: string
  readonly [field: string]: unknown
}

/** The list result envelope. */
export type MessageFeedbackListResult =
  | { readonly ok: true, readonly value: { readonly items: readonly MessageFeedbackItem[] } }
  | { readonly ok: false, readonly error: MessageFeedbackError }

/** The put result envelope. */
export type MessageFeedbackPutResult =
  | { readonly ok: true, readonly value: MessageFeedbackItem }
  | { readonly ok: false, readonly error: MessageFeedbackError }

/** The delete result envelope. */
export type MessageFeedbackDeleteResult =
  | { readonly ok: true, readonly value: { readonly absent: true } }
  | { readonly ok: false, readonly error: MessageFeedbackError }

/** The read evidence one message's feedback controls carry (the dsh
 * `FeedbackRecord`: only present members are set). */
export interface FeedbackRecord {
  readonly text?: string
  readonly category?: FeedbackCategory
}

/** The developer-facing description of one business failure code (the dsh
 * controller's `describe` verbatim). */
export function describeFeedbackCode(code: string): string {
  switch (code) {
    case 'session-not-found': return 'this session is no longer persisted'
    case 'target-not-found': return 'this message is not a persisted assistant message'
    case 'version-conflict': return 'feedback changed elsewhere'
    case 'note-blank': return 'a note must contain a non-whitespace character'
    case 'note-too-large': return 'the note is too long'
    default: return code
  }
}

/** Read one session's whole feedback sidecar (the `messageFeedback.list`). */
export async function messageFeedbackList(
  rpc: RpcCaller,
  sessionId: string,
): Promise<MessageFeedbackListResult> {
  return callApi<MessageFeedbackListResult>(rpc, 'messageFeedback/list', { sessionId })
}

/** Create or replace one message's feedback against the observed version (the
 * `messageFeedback.put`). `ifVersion` is `null` for the first rating. */
export async function messageFeedbackPut(
  rpc: RpcCaller,
  sessionId: string,
  messageId: string,
  rating: MessageFeedbackRating,
  entry: FeedbackRecord,
  ifVersion: string | null,
): Promise<MessageFeedbackPutResult> {
  return callApi<MessageFeedbackPutResult>(rpc, 'messageFeedback/put', {
    sessionId,
    messageId,
    rating,
    ...entry.text === undefined ? {} : { note: entry.text },
    ...entry.category === undefined ? {} : { category: entry.category },
    ifVersion,
  })
}

/** Remove one message's feedback under the observed version (the
 * `messageFeedback.delete`). */
export async function messageFeedbackDelete(
  rpc: RpcCaller,
  sessionId: string,
  messageId: string,
  ifVersion: string,
): Promise<MessageFeedbackDeleteResult> {
  return callApi<MessageFeedbackDeleteResult>(rpc, 'messageFeedback/delete', {
    sessionId,
    messageId,
    ifVersion,
  })
}

/** Record one session-level remark through the live session (the
 * `sessionFeedback.record`; an unknown session answers its own envelope). */
export async function sessionFeedbackRecord(
  rpc: RpcCaller,
  sessionId: string,
  entry: FeedbackRecord,
): Promise<{ readonly ok: boolean, readonly error?: MessageFeedbackError }> {
  return callApi<{ readonly ok: boolean, readonly value?: unknown, readonly error?: MessageFeedbackError }>(
    rpc,
    'sessionFeedback/record',
    { sessionId, ...entry.text === undefined ? {} : { text: entry.text }, ...entry.category === undefined ? {} : { category: entry.category } },
  )
}
