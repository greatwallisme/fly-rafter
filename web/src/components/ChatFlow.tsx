/** The chat timeline (W1-e-3; sample chat DOM transcribed).
 *
 * Rows derive from the durable session events the follow snapshot carried and
 * live frames appended. A wire event is the envelope `{type, seq, time, data}`:
 * the payload document (the message object, the tool call fields, the turn
 * bounds) lives under `data` (fr-wire `SessionEvent` serialization), so the
 * readers here unfold `data` before reading payload fields. Unknown event
 * types render as a quiet skipped row — never a fabricated card.
 */

import { Fragment, useState, type JSX } from 'react'
import type { SessionEventLike, AssistantStreamFrame } from '../api/stream.ts'
import type { TimelineState } from '../state/app-store.ts'
import { IconThinkOutlineRegular } from './icons.tsx'
import { AssistantMarkdown, assistantContentOf, blocksOf, type ImageAttachment } from './AssistantMarkdown.tsx'
import { MarkdownText } from './ui-primitives/markdown/MarkdownText.tsx'
import { MARKDOWN_LABELS } from './markdown-labels.ts'

/** The chat flow column's presentation inputs. */
export interface ChatFlowProps {
  readonly sessionId: string | undefined
  readonly timeline: TimelineState
  /** The per-message action row seat (W5-e-0b): copy/branch plus the
   * feedback controls. Absent renders no action row at all. */
  readonly actions?: MessageActions
  /** The turn-tail seat (W5-e-3; the dsh `conversation.chat.turnTail`):
   * rendered right after a `turn/end` event closes its turn, so a turn's
   * deliverables (presented files, changed files) and the branch action sit at
   * that turn's foot exactly as the dsh slot does. The `endSeq` is the
   * `turn/end` event's seq — the fork boundary the branch action sends (dsh
   * `forkAt(seq)`). Absent renders no turn tail. */
  readonly turnTail?: (turn: number, endSeq: number) => JSX.Element | null
  /** Resolve one image attachment reference to a displayable URL for the
   * assistant image gallery (the dsh `loadImage`). Absent renders no picture. */
  readonly loadImage?: ((attachment: ImageAttachment) => string | undefined) | undefined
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

/** Join one content array's `reasoning` parts into one block, `undefined` when
 * the array carries none (PRD 18.5: the timeline renders reasoning alongside
 * text; the dsh `ReasoningRow` folds every reasoning block of one message into
 * a single disclosure). */
function reasoningTextOf(content: unknown): string | undefined {
  if (!Array.isArray(content)) return undefined
  let found = false
  const joined = content.map((block) => {
    if (typeof block === 'object' && block !== null) {
      const record = block as Record<string, unknown>
      if (record.type === 'reasoning' && typeof record.text === 'string') {
        found = true
        return record.text
      }
    }
    return ''
  }).join('')
  return found ? joined : undefined
}

/** The reasoning text of one message payload (the direct content carrier, then
 * the assistant message's nested one). */
function reasoningTextOfEvent(event: SessionEventLike): string | undefined {
  const payload = payloadOf(event)
  const direct = reasoningTextOf(payload.content)
  if (direct !== undefined) return direct
  const message = payload.message
  if (typeof message === 'object' && message !== null) {
    return reasoningTextOf((message as Record<string, unknown>).content)
  }
  return undefined
}

/** The first line of a reasoning text (the collapsed summary the sample's
 * `thinkRow` shows; a blank leading line is skipped so the summary is the
 * first non-empty line). */
function firstLineOf(text: string): string {
  for (const line of text.split('\n')) {
    const trimmed = line.trim()
    if (trimmed !== '') return trimmed
  }
  return ''
}

/** The tool name of one `tool/call` event's payload. */
function toolNameOf(event: SessionEventLike): string {
  const name = payloadOf(event).name
  return typeof name === 'string' ? name : ''
}

/** One message id, carried by an `assistant/message` payload's `message.id`. */
function messageIdOf(event: SessionEventLike): string | undefined {
  const message = payloadOf(event).message
  if (typeof message !== 'object' || message === null) return undefined
  const id = (message as Record<string, unknown>).id
  return typeof id === 'string' && id !== '' ? id : undefined
}

/** The per-message action row (sample `turnTail` + `iconActions`): copy and
 * branch, plus the feedback seat the caller fills. Actions the backend does
 * not expose stay out — the row never advertises a dead affordance. */
export interface MessageActions {
  readonly onCopy?: (text: string) => void
  /** The feedback controls seat (rendered after copy). */
  readonly feedback?: (messageId: string) => JSX.Element | null
}

/** The reasoning disclosure (the sample `thinkRow`, transcribed: the
 * `disclosureRoot reasoningRoot` root, the `disclosureRow` button with the think
 * glyph + hover chevron, the `reasoningTitle`, the `toolSep` decoration, the
 * `reasoningSummary` first-line, and the `thinkBody` full text). The text is
 * React-escaped verbatim — the sample's `escapeHtml` equivalent, never a rich
 * render. Collapsed shows the summary; opening mirrors the sample
 * `bindDisclosures` toggle (`data-expanded` + `hidden`). */
function ReasoningRow({ text }: { readonly text: string }): JSX.Element {
  const [open, setOpen] = useState(false)
  return (
    <div className="disclosureRoot reasoningRoot" data-expanded={open ? '' : undefined}>
      <div className="disclosureHeader">
        <button
          type="button"
          className="disclosureRow"
          data-expandable="true"
          aria-expanded={open}
          onClick={() => { setOpen(!open) }}
        >
          <span className="disclosureLeading" aria-hidden="true">
            <span className="disclosureIconIdle"><IconThinkOutlineRegular /></span>
            <span className="disclosureChevronHover">
              <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.4"><path d="m4 6 3-3 3 3M4 8l3 3 3-3" strokeLinecap="round" strokeLinejoin="round" /></svg>
            </span>
          </span>
          <span className="disclosureTitle reasoningTitle">思考</span>
          <span className="toolSep" data-shimmer-decoration aria-hidden="true" />
          <span className="reasoningSummary" data-streaming="false">
            <span className="reasoningSummaryText">{firstLineOf(text)}</span>
          </span>
        </button>
      </div>
      <div className="disclosureBody" hidden={!open}>
        <div className="thinkBody">
          <MarkdownText text={text} labels={MARKDOWN_LABELS} variant="compact" />
        </div>
      </div>
    </div>
  )
}

/** One timeline row. */
function TimelineRow(props: {
  readonly event: SessionEventLike
  readonly actions?: MessageActions
  readonly loadImage?: ((attachment: ImageAttachment) => string | undefined) | undefined
}): JSX.Element {
  const { event } = props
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
    const content = assistantContentOf(payloadOf(event))
    // Reasoning is owned by the ReasoningRow disclosure above (the dsh
    // ReasoningRow; the turn-process fold is a Phase 2 concern), so the
    // AssistantMarkdown body receives every other block — text, image, and the
    // JsonBlock fallback — and never double-renders the reasoning.
    const blocks = blocksOf(content).filter((block) => block.kind !== 'reasoning')
    const messageId = messageIdOf(event)
    const text = messageTextOf(event)
    const reasoning = reasoningTextOfEvent(event)
    const actions = props.actions
    const showActions = actions !== undefined
      && (actions.onCopy !== undefined
        || (actions.feedback !== undefined && messageId !== undefined))
    return (
      <div className="flowItem flowItemResponse" data-chat-group-part="response">
        {reasoning === undefined || reasoning.trim() === ''
          ? null
          : <ReasoningRow text={reasoning} />}
        <AssistantMarkdown blocks={blocks} streaming={false} loadImage={props.loadImage} />
        {showActions
          ? (
              <div className="turnTail">
                <div className="turnTailActions">
                  <div className="iconActions">
                    {actions.onCopy !== undefined
                      ? (
                          <button
                            type="button"
                            className="iconAction"
                            aria-label="复制"
                            title="复制"
                            onClick={() => { actions.onCopy?.(text) }}
                          >
                            <svg width="15" height="15" viewBox="0 0 15 15" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><rect x="5" y="5" width="7.5" height="7.5" rx="1.5" /><path d="M9.5 5V3.5A1.5 1.5 0 0 0 8 2H3.5A1.5 1.5 0 0 0 2 3.5V8a1.5 1.5 0 0 0 1.5 1.5H5" strokeLinejoin="round" /></svg>
                          </button>
                        )
                      : null}
                    {actions.feedback !== undefined && messageId !== undefined
                      ? actions.feedback(messageId)
                      : null}
                    <span className="iconActionTime">{formatTime(event.time)}</span>
                  </div>
                </div>
              </div>
            )
          : null}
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

/** The turn ordinal one `turn/end` event closes (its payload `turn`), or
 * `undefined` for any other event. */
function closedTurnOf(event: SessionEventLike): number | undefined {
  if (event.type !== 'turn/end') return undefined
  const turn = payloadOf(event).turn
  return typeof turn === 'number' && Number.isSafeInteger(turn) ? turn : undefined
}

/** The chat flow column (W5-e-0b adds the per-message action row seat; W5-e-3
 * adds the turn-tail seat). */
export function ChatFlow(props: ChatFlowProps): JSX.Element {
  const timeline = props.timeline
  return (
    <div className="chatRoot">
      <div className="chatScroll">
        <div className="chatColumn" data-chat-flow="">
          {timeline.events.map((event) => {
            const turnTail = props.turnTail
            const closed = turnTail === undefined ? undefined : closedTurnOf(event)
            return (
              <Fragment key={`${String(event.seq)}`}>
                <TimelineRow event={event} actions={props.actions} loadImage={props.loadImage} />
                {closed === undefined || turnTail === undefined
                  ? null
                  : turnTail(closed, event.seq)}
              </Fragment>
            )
          })}
          <ShimmerRow frames={timeline.assistant} />
          <TerminalRow terminal={timeline.terminal} />
        </div>
        <div className="turnSpacer" data-chat-turn-spacer aria-hidden="true" />
      </div>
    </div>
  )
}
