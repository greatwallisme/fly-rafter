/** The chat timeline (W1-e-3; sample chat DOM transcribed).
 *
 * Rows derive from the durable session events the follow snapshot carried and
 * live frames appended. A wire event is the envelope `{type, seq, time, data}`:
 * the payload document (the message object, the tool call fields, the turn
 * bounds) lives under `data` (fr-wire `SessionEvent` serialization), so the
 * readers here unfold `data` before reading payload fields. Unknown event
 * types render as a quiet skipped row — never a fabricated card.
 */

import type { JSX } from 'react'
import type { SessionEventLike, AssistantStreamFrame } from '../api/stream.ts'
import type { TimelineState } from '../state/app-store.ts'

/** The chat flow column's presentation inputs. */
export interface ChatFlowProps {
  readonly sessionId: string | undefined
  readonly timeline: TimelineState
}

/** The payload document of one wire event (the `data` member). */
function payloadOf(event: SessionEventLike): Record<string, unknown> {
  const data = event.data
  return typeof data === 'object' && data !== null && !Array.isArray(data)
    ? data as Record<string, unknown>
    : {}
}

/** Extract the plain text of one message payload's content (the user message
 * IS the content carrier; the assistant message nests it under `message`).
 * The rendered text is exactly the stored content, never paraphrased. */
function messageTextOf(event: SessionEventLike): string {
  const payload = payloadOf(event)
  const direct = contentText(payload.content)
  if (direct !== undefined) return direct
  const message = payload.message
  if (typeof message === 'object' && message !== null) {
    const nested = contentText((message as Record<string, unknown>).content)
    if (nested !== undefined) return nested
  }
  return ''
}

/** Join one content array's text parts; `undefined` when the shape is not a
 * content array (so the caller can try the nested carrier). */
function contentText(content: unknown): string | undefined {
  if (!Array.isArray(content)) return undefined
  return content.map((block) => {
    if (typeof block === 'object' && block !== null) {
      const record = block as Record<string, unknown>
      if (record.type === 'text' && typeof record.text === 'string') return record.text
    }
    return ''
  }).join('')
}

/** The tool name of one `tool/call` event's payload. */
function toolNameOf(event: SessionEventLike): string {
  const name = payloadOf(event).name
  return typeof name === 'string' ? name : ''
}

/** One timeline row. */
function TimelineRow({ event }: { readonly event: SessionEventLike }): JSX.Element {
  const type = event.type
  if (type === 'user/message') {
    return (
      <div className="flowItem flowUserRow">
        <div className="flowUserStack">
          <div className="userBubble">{messageTextOf(event)}</div>
          <span className="userMeta">{formatTime(event.time)}</span>
        </div>
      </div>
    )
  }
  if (type === 'assistant/message') {
    return (
      <div className="flowItem flowItemResponse" data-chat-group-part="response">
        <div className="assistantRoot"><div className="assistantBody">{messageTextOf(event)}</div></div>
      </div>
    )
  }
  if (type === 'tool/call') {
    return (
      <div className="flowItem toolRoot">
        <div className="disclosureRoot">
          <div className="disclosureHeader">
            <button type="button" className="disclosureRow" data-expandable="true">
              <span className="disclosureLeading" aria-hidden="true"><span className="disclosureIconIdle" /></span>
              <span className="disclosureTitle toolTitle">{toolNameOf(event)}</span>
              <span className="toolSep" data-shimmer-decoration aria-hidden="true" />
              <span className="toolSummary">{messageTextOf(event)}</span>
            </button>
          </div>
        </div>
      </div>
    )
  }
  return (
    <div className="flowItem" data-skipped-type={type} />
  )
}

/** The wall-clock label of one event's epoch-ms time (`HH:MM`, the sample's
 * user-meta form; an absent time renders no meta). */
function formatTime(time: unknown): string {
  if (typeof time !== 'number' || !Number.isFinite(time) || time <= 0) return ''
  const date = new Date(time)
  const hh = String(date.getHours()).padStart(2, '0')
  const mm = String(date.getMinutes()).padStart(2, '0')
  return `${hh}:${mm}`
}

/** The streaming shimmer line (sample `chatRunning` row geometry; the copy
 * and the model-pulse structure are the sample's). */
function ShimmerRow({ frames }: { readonly frames: readonly AssistantStreamFrame[] }): JSX.Element | null {
  if (frames.length === 0) return null
  const last = frames[frames.length - 1]
  if (last.type === 'end') return null
  return (
    <div className="flowItem chatRunning">
      <span className="runningDivider" aria-hidden="true" />
      <span className="runningContent">
        <span className="runningText shimmer" data-shimmer="true">
          <span className="shimmerContent">正在生成…</span>
        </span>
      </span>
    </div>
  )
}

/** The terminal error row (the stream's failure, rendered verbatim). */
function TerminalRow({ terminal }: { readonly terminal: TimelineState['terminal'] }): JSX.Element | null {
  if (terminal === undefined) return null
  if (terminal.error === undefined) return null
  return (
    <div className="flowItem">
      <div className="searchStatus">{terminal.error}</div>
    </div>
  )
}

/** The chat flow column. */
export function ChatFlow(props: ChatFlowProps): JSX.Element {
  const timeline = props.timeline
  return (
    <div className="chatRoot">
      <div className="chatScroll">
        <div className="chatColumn" data-chat-flow="">
          {timeline.events.map((event) => (
            <TimelineRow key={`${String(event.seq)}`} event={event} />
          ))}
          <ShimmerRow frames={timeline.assistant} />
          <TerminalRow terminal={timeline.terminal} />
        </div>
        <div className="turnSpacer" data-chat-turn-spacer aria-hidden="true" />
      </div>
    </div>
  )
}
