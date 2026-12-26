/** The chat timeline: the durable session log projected into dsh's 15
 * conversation node kinds (LEDGER E) and rendered row by row.
 *
 * The derivation lives in `timeline.ts` (`deriveTimeline`): it collapses the
 * flat event log + live assistant stream into ordered {@link TimelineRow}s, each
 * tagged with its turn and how whole-turn folding treats it. This component owns
 * only presentation: the per-turn process open/closed state and the DOM.
 *
 * A wire event is the envelope `{type, seq, time, data}`; the derivation unfolds
 * `data` before reading fields. Unknown event types render an explicit unknown
 * surface (a quiet JsonBlock), never a fabricated card.
 */

import { Fragment, memo, useLayoutEffect, useMemo, useRef, useState, type JSX } from 'react'
import { AssistantMarkdown, type ImageAttachment } from './AssistantMarkdown.tsx'
import { pathImagesFor, producedFileMentions } from './chat-file-media.ts'
import { UserText } from './secret/UserText.tsx'
import { ToolCard } from './tool/ToolCard.tsx'
import { todoHistoryOf } from './tool/models/todo-history.ts'
import { MarkdownText } from './ui-primitives/markdown/MarkdownText.tsx'
import { JsonBlock } from './ui-primitives/markdown/JsonBlock.tsx'
import { MARKDOWN_LABELS } from './markdown-labels.ts'
import { CHAT_LABELS, label } from './chat-labels.ts'
import { formatExactTokens, formatMessageClock, formatRunDuration } from './timeline-format.ts'
import { deriveTimeline, type TimelineNode, type UsageTotals } from './timeline.ts'
import type { TimelineState } from '../state/app-store.ts'
import { IconThinkOutlineRegular } from './icons.tsx'
import { shouldFoldTurn, useChatPreferences } from './chat-preferences.ts'
import { WorkflowRunRow } from './workflow/WorkflowRunRow.tsx'
import {
  deriveWorkflowRunRows,
  mergeWorkflowTimelineRows,
  type ChatTimelineNode,
  type ChatTimelineRow,
} from './workflow/workflow-run-timeline.ts'

/** The per-message action seat (copy plus the feedback controls). */
export interface MessageActions {
  readonly onCopy?: (text: string) => void
  /** The feedback controls seat (rendered after copy). */
  readonly feedback?: (messageId: string) => JSX.Element | null
}

export interface ChatFlowProps {
  readonly sessionId: string | undefined
  readonly timeline: TimelineState
  /** The per-message action seat: copy plus the feedback controls. Absent
   * renders no action row. */
  readonly actions?: MessageActions
  /** Resolve one image attachment reference to a displayable URL. */
  readonly loadImage?: ((attachment: ImageAttachment) => string | undefined) | undefined
  /** The session workspace root: file-tool summaries show paths relative to it
   * and the tool cards resolve relative workdirs against it. */
  readonly cwd?: string | undefined
  /** Fork the session at a turn/end seq (the turn-tail branch action). */
  readonly onBranch?: ((endSeq: number) => void) | undefined
  /** Domain footer cards for a turn's foot (the delivered-files seat). Rendered
   * right after the turn-tail row; absent turns render nothing. */
  readonly turnFoot?: ((turn: number) => JSX.Element | null) | undefined
  /** Open the trajectory viewing one tool call's record (the dsh `inspectCall`). */
  readonly onInspectCall?: ((callId: string) => void) | undefined
  /** Open a produced file path in the right dock (the dsh `chatFileMentions`
   * opener). Absent leaves inline-code file mentions inert. */
  readonly onOpenFile?: ((path: string) => void) | undefined
  /** The per-turn produced/presented file paths (the closing turn's
   * deliverables), keyed by turn — the inline-code mention vocabulary. */
  readonly turnProducedPaths?: ReadonlyMap<number, readonly string[]> | undefined
  /** Open a live workflow member's child session (only when locally available). */
  readonly onOpenWorkflowMember?: ((childId: string) => void) | undefined
  /** Whether a workflow member's child session is locally available. */
  readonly workflowMemberAvailable?: ((childId: string) => boolean) | undefined
  /** Load one older history page into the timeline (the dsh
   * `use-chat-navigation.loadEarlier`). Absent renders no seat — the dsh
   * seat only mounts while the timeline reports `hasMore`. */
  readonly onLoadEarlier?: (() => void) | undefined
  /** Whether an older page is in flight (the dsh `loadingOlder` flag). */
  readonly loadEarlierPending?: boolean | undefined
}

/** The first non-empty line of a text (the collapsed reasoning summary). */
function firstLineOf(text: string): string {
  for (const line of text.split('\n')) {
    const trimmed = line.trim()
    if (trimmed !== '') return trimmed
  }
  return ''
}

/** The stopped/failed/worked/took label of a turn-process disclosure. */
function processLabel(node: Extract<TimelineNode, { kind: 'turn-process' }>): string {
  if (node.stopped) return CHAT_LABELS.stopped
  if (node.failed) return CHAT_LABELS.turnProcessFailed
  return CHAT_LABELS.turnProcessWorked
}

/** The turn-process disclosure (the dsh `TurnProcessNodeView`): the duration /
 * status control above the turn's folded process content. The duration digits
 * use a code font; only a normal completion with both bounds shows one. */
function TurnProcessRow({ node, open, setOpen }: {
  readonly node: Extract<TimelineNode, { kind: 'turn-process' }>
  readonly open: boolean
  readonly setOpen: (open: boolean) => void
}): JSX.Element {
  const canCollapse = node.collapseable
  const duration = node.elapsedMs === undefined ? undefined : formatRunDuration(node.elapsedMs)
  return (
    <div className="flowItem turnProcessRow">
      <button
        type="button"
        className="turnProcessControl"
        data-open={open || undefined}
        data-turn-process={node.turn}
        disabled={!canCollapse}
        aria-expanded={canCollapse ? open : undefined}
        onClick={(event) => {
          event.currentTarget.focus()
          setOpen(!open)
        }}
      >
        <span className="turnProcessLabel">
          {processLabel(node)}
          {node.stopped || node.failed || duration === undefined
            ? null
            : (
                <>
                  {duration.map((part, index) => (
                    <span key={index} className={part.numeric ? 'turnProcessNumber' : undefined}>{part.text}</span>
                  ))}
                </>
              )}
        </span>
        {canCollapse
          ? (
              <svg className="turnProcessChevron" width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden="true"><path d="m3.5 5 3.5 3.5L10.5 5" strokeLinecap="round" strokeLinejoin="round" /></svg>
            )
          : null}
      </button>
    </div>
  )
}

/** The reasoning disclosure (the dsh `ReasoningRow`): the think glyph, the
 * `思考` title, the shimmer separator, and the first-line summary; opening
 * renders the full reasoning Markdown in compact typography. The collapsed
 * summary and its separator appear only when there is something to preview
 * (the dsh `data-preview` gate, the settled `settledReasoningPreview` policy):
 * with an empty first line the row shows the title alone, never a dangling
 * separator dot. */
function ReasoningRow({ text, previewEnabled }: { readonly text: string, readonly previewEnabled: boolean }): JSX.Element {
  const [open, setOpen] = useState(false)
  const summary = firstLineOf(text).replaceAll('**', '')
  const preview = previewEnabled && !open && summary !== ''
  return (
    <div className="disclosureRoot reasoningRoot" data-expanded={open ? '' : undefined} data-preview={preview ? '' : undefined}>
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
          </span>
          <span className="disclosureTitle reasoningTitle">{CHAT_LABELS.think}</span>
          <span className="toolSep reasoningSeparator" data-shimmer-decoration aria-hidden="true" />
          <span className="reasoningSummary" data-streaming="false">
            <span className="reasoningSummaryText">{summary}</span>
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

/** The action row (the dsh `MessageIconActions`): copy plus the feedback seat,
 * and a clock. */
function IconActions({ text, time, actions, messageId }: {
  readonly text: string
  readonly time: number
  readonly actions: MessageActions | undefined
  readonly messageId: string | undefined
}): JSX.Element | null {
  if (actions === undefined) return null
  const showCopy = actions.onCopy !== undefined
  const showFeedback = actions.feedback !== undefined && messageId !== undefined
  if (!showCopy && !showFeedback) return null
  return (
    <div className="iconActions">
      {showCopy
        ? (
            <button type="button" className="iconAction" aria-label={CHAT_LABELS.copy} title={CHAT_LABELS.copy} onClick={() => { actions.onCopy?.(text) }}>
              <svg width="15" height="15" viewBox="0 0 15 15" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><rect x="5" y="5" width="7.5" height="7.5" rx="1.5" /><path d="M9.5 5V3.5A1.5 1.5 0 0 0 8 2H3.5A1.5 1.5 0 0 0 2 3.5V8a1.5 1.5 0 0 0 1.5 1.5H5" strokeLinejoin="round" /></svg>
            </button>
          )
        : null}
      {showFeedback ? actions.feedback?.(messageId) : null}
      <span className="iconActionTime">{formatMessageClock(time)}</span>
    </div>
  )
}

/** The usage pill (the dsh `TurnUsagePanel` trigger): the consumed total; the
 * full breakdown is a shell detail dialog (Phase 6). */
function UsagePill({ usage }: { readonly usage: UsageTotals | undefined }): JSX.Element | null {
  if (usage === undefined) return null
  return (
    <span className="turnUsagePill" title={CHAT_LABELS.usageTitle}>
      {label(CHAT_LABELS.usageConsumed, { total: `${formatExactTokens(usage.totalTokens)} tok` })}
    </span>
  )
}

/** One user or steering bubble. The action row carries the copy affordance
 * (the dsh user row's `MessageIconActions`: clock then a copy button). */
function UserBubble({ text, time, variant, actions }: { readonly text: string; readonly time: number; readonly variant: 'user' | 'steering'; readonly actions: MessageActions | undefined }): JSX.Element {
  const copy = actions?.onCopy
  return (
    <div className="flowItem flowUserRow" data-steering={variant === 'steering' || undefined}>
      <div className="flowUserStack">
        <div className="userBubble"><UserText text={text} interactive /></div>
        <span className="userMeta">
          {formatMessageClock(time)}
          {copy !== undefined
            ? (
                <button type="button" className="iconAction userCopy" aria-label={CHAT_LABELS.copy} title={CHAT_LABELS.copy} onClick={() => { copy(text) }}>
                  <svg width="15" height="15" viewBox="0 0 15 15" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><rect x="5" y="5" width="7.5" height="7.5" rx="1.5" /><path d="M9.5 5V3.5A1.5 1.5 0 0 0 8 2H3.5A1.5 1.5 0 0 0 2 3.5V8a1.5 1.5 0 0 0 1.5 1.5H5" strokeLinejoin="round" /></svg>
                </button>
              )
            : null}
        </span>
      </div>
    </div>
  )
}

/** The collapsed tool-set-change context row (the dsh `ContextInjectionRow`):
 * the only context kind the Chat transcript keeps (see {@link visibleInChat}).
 * When every block is a tool addition/removal the row names the change (one by
 * name, or the batch counts) exactly as dsh does; a mixed row keeps the generic
 * injected-context title and renders the opaque content, matching dsh's
 * `toolBlocks !== undefined` split. Every other injected context stays in the
 * Trajectory ledger alone. */
function ContextRow({ node }: { readonly node: Extract<TimelineNode, { kind: 'context' }> }): JSX.Element {
  const [open, setOpen] = useState(false)
  const toolBlocks = node.content.filter((block) => {
    const type = (block as { type?: unknown } | null)?.type
    return type === 'tool-addition' || type === 'tool-removal'
  })
  const allToolBlocks = node.content.length > 0 && toolBlocks.length === node.content.length
  const toolName = (block: unknown): string => {
    const name = (block as { toolName?: unknown } | null)?.toolName
    return typeof name === 'string' ? name : ''
  }
  const added = toolBlocks.flatMap((block) => (block as { type?: unknown }).type === 'tool-addition' ? [toolName(block)] : [])
  const removed = toolBlocks.flatMap((block) => (block as { type?: unknown }).type === 'tool-removal' ? [toolName(block)] : [])
  const single = toolBlocks.length === 1 ? toolBlocks[0] : undefined
  // dsh picks the tool-change title only when EVERY block is a tool change; a
  // mixed context (tool change beside recall text) is the generic injection.
  const title = !allToolBlocks
    ? CHAT_LABELS.contextInjection
    : single !== undefined
      ? label((single as { type?: unknown }).type === 'tool-addition' ? CHAT_LABELS.toolAdded : CHAT_LABELS.toolRemoved, { name: toolName(single) })
      : added.length > 0 && removed.length > 0
        ? label(CHAT_LABELS.toolsChanged, { added: added.length, removed: removed.length })
        : added.length > 0
          ? label(CHAT_LABELS.toolsAddedCount, { count: added.length })
          : label(CHAT_LABELS.toolsRemovedCount, { count: removed.length })
  return (
    <div className="flowItem contextRow">
      <div className="disclosureRoot" data-expanded={open ? '' : undefined}>
        <div className="disclosureHeader">
          <button
            type="button"
            className="disclosureRow"
            data-expandable="true"
            aria-expanded={open}
            onClick={() => { setOpen(!open) }}
          >
            <span className="disclosureTitle">{title}</span>
          </button>
        </div>
        <div className="disclosureBody" hidden={!open}>
          <div className="contextBodyFrame">
            {allToolBlocks
              ? (
                  <>
                    {added.length > 0 ? <div>{label(CHAT_LABELS.toolsAdded, { names: added.join(', ') })}</div> : null}
                    {removed.length > 0 ? <div>{label(CHAT_LABELS.toolsRemoved, { names: removed.join(', ') })}</div> : null}
                  </>
                )
              : <JsonBlock label={CHAT_LABELS.contextInjection} payload={node.content} truncatedLabel={(total) => label(CHAT_LABELS.jsonTruncated, { total })} />}
          </div>
        </div>
      </div>
    </div>
  )
}

/** The turn-trigger notice (the dsh `TurnTriggerNodeView`): the recorded source
 * names the title; expanding shows the recorded body. */
function TurnTriggerRow({ node }: { readonly node: Extract<TimelineNode, { kind: 'turn-trigger' }> }): JSX.Element {
  const [open, setOpen] = useState(false)
  const kind = typeof node.source.kind === 'string' ? node.source.kind : ''
  const title = (() => {
    switch (kind) {
      case 'goal': return CHAT_LABELS.triggerGoal
      case 'agent-message': return CHAT_LABELS.triggerAgent
      case 'team-message': return CHAT_LABELS.triggerTeam
      case 'subagent-settled': return CHAT_LABELS.triggerSubagent
      case 'webhook': return typeof node.source.provider === 'string' && node.source.provider === 'github' ? CHAT_LABELS.triggerGithub : CHAT_LABELS.triggerWebhook
      case 'schedule': return CHAT_LABELS.triggerSchedule
      case 'tool-jobs': return CHAT_LABELS.triggerJob
      case 'cordis-host-runner': return CHAT_LABELS.triggerPlugin
      default: return CHAT_LABELS.triggerRequest
    }
  })()
  return (
    <section className="flowItem turnTriggerRow" data-turn-trigger>
      <button className="turnTriggerHeader" type="button" aria-expanded={open} onClick={() => { setOpen(!open) }}>
        <span className="turnTriggerTitle">{title}</span>
        <span className="turnTriggerTime">{formatMessageClock(node.time)}</span>
      </button>
      {open
        ? (
            <div className="turnTriggerBody">
              <p className="turnTriggerExplanation">{CHAT_LABELS.triggerExplanation}</p>
              <div className="turnTriggerContent">
                <JsonBlock label={CHAT_LABELS.triggerRequest} payload={node.content} truncatedLabel={(total) => label(CHAT_LABELS.jsonTruncated, { total })} />
              </div>
            </div>
          )
        : null}
    </section>
  )
}

/** The system-prompt disclosure (the dsh `SystemPromptRow`): a collapsed row
 * whose expanded body is the complete model-facing prompt text. */
function SystemPromptRow({ node }: { readonly node: Extract<TimelineNode, { kind: 'system-prompt' }> }): JSX.Element {
  const [open, setOpen] = useState(false)
  return (
    <div className="flowItem systemPromptRow">
      <div className="disclosureRoot" data-expanded={open ? '' : undefined}>
        <div className="disclosureHeader">
          <button
            type="button"
            className="disclosureRow"
            data-expandable="true"
            aria-expanded={open}
            onClick={() => { setOpen(!open) }}
          >
            <span className="disclosureTitle">{node.update ? CHAT_LABELS.systemPromptUpdate : CHAT_LABELS.systemPrompt}</span>
          </button>
        </div>
        <div className="disclosureBody" hidden={!open}>
          <div className="systemPromptBody" data-system-prompt-body>
            <pre className="opaqueBody">{node.text}</pre>
          </div>
        </div>
      </div>
    </div>
  )
}

/** One assistant step: reasoning disclosures, then the Markdown body, then the
 * action row (when it is the closing answer and the seat is wired). The
 * reasoning of a closing answer is process content, so it hides when its turn is
 * folded (the answer text stays visible). */
function AssistantStepRow({ node, actions, loadImage, showActions, hideReasoning, openFile, producedPaths, previewReasoning }: {
  readonly node: Extract<TimelineNode, { kind: 'assistant-step' }>
  readonly actions: MessageActions | undefined
  readonly loadImage: ChatFlowProps['loadImage']
  readonly showActions: boolean
  readonly hideReasoning: boolean
  readonly openFile: ChatFlowProps['onOpenFile']
  readonly producedPaths: readonly string[] | undefined
  readonly previewReasoning: boolean
}): JSX.Element {
  const reasoning = node.blocks.flatMap((block) => block.kind === 'reasoning' ? [block.text] : []).join('')
  const bodyBlocks = node.blocks.filter((block) => block.kind !== 'reasoning')
  const text = node.blocks.flatMap((block) => block.kind === 'text' ? [block.text] : []).join('')
  // The vocabulary is pinned once per render base: MarkdownText memoizes it, so
  // a fresh object per chunk would rebuild its component table.
  const pathImages = useMemo(() => typeof document === 'undefined' ? undefined : pathImagesFor(document.baseURI), [])
  const fileMentions = useMemo(() => openFile === undefined || producedPaths === undefined || producedPaths.length === 0
    ? undefined
    : producedFileMentions(producedPaths, openFile, (path) => `打开 ${path}`), [openFile, producedPaths])
  // A reasoning block that carries no visible text (a synthetic `思考` label, a
  // blank lead) paints no disclosure row: the answer body follows alone (the
  // dsh ReasoningRow renders only non-empty reasoning).
  const showReasoning = reasoning.trim() !== '' && !hideReasoning
  return (
    <div className="flowItem flowItemResponse" data-chat-group-part="response">
      {showReasoning ? <ReasoningRow text={reasoning} previewEnabled={previewReasoning} /> : null}
      <AssistantMarkdown blocks={bodyBlocks} streaming={node.streaming} loadImage={loadImage} fileMentions={fileMentions} pathImages={pathImages} />
      {showActions
        ? (
            <div className="turnTail">
              <div className="turnTailActions">
                <IconActions text={text} time={node.time} actions={actions} messageId={node.messageId} />
              </div>
            </div>
          )
        : null}
    </div>
  )
}

/** One generic command card (the dsh `GenericCommandCard`): the `/name args`
 * and its outcome, when recorded. */
function CommandRow({ node }: { readonly node: Extract<TimelineNode, { kind: 'command' }> }): JSX.Element {
  return (
    <div className="flowItem commandRow">
      <div className="commandCard">
        <span className="commandName">/{node.name}</span>
        {node.args === '' ? null : <span className="commandArgs">{node.args}</span>}
        {node.outcome === undefined ? null : <span className="commandOutcome">{node.outcome}</span>}
      </div>
    </div>
  )
}

/** The compaction marker (the dsh `CompactionItem` / `CompactionCommandCard`):
 * a disclosure whose summary cites the shadowed counts and whose body is the
 * Markdown compaction summary. */
function CompactionRow({ node }: {
  readonly node: Extract<TimelineNode, { kind: 'compaction' | 'manual-compaction' }>
}): JSX.Element {
  const [open, setOpen] = useState(false)
  const manual = node.kind === 'manual-compaction'
  const shadowedItemCount = node.kind === 'compaction' ? node.shadowedItemCount : null
  const shadowedTokenCount = node.kind === 'compaction' ? node.shadowedTokenCount : null
  const expandable = node.summary !== null
  const isOpen = expandable && open
  const title = manual ? CHAT_LABELS.compactionCommandTitle : CHAT_LABELS.compaction
  const summary = shadowedItemCount !== null && shadowedTokenCount !== null
    ? label(CHAT_LABELS.compactionCompleted, { items: shadowedItemCount, tokens: shadowedTokenCount })
    : expandable ? CHAT_LABELS.compactionExpand : CHAT_LABELS.compactionUnavailable
  return (
    <div className="flowItem compactionRow">
      <button type="button" className="compactionButton" disabled={!expandable} aria-expanded={expandable ? isOpen : undefined} onClick={() => { setOpen((value) => !value) }}>
        <span className="compactionTitle">{title}</span>
        <span className="compactionSep" aria-hidden="true" />
        <span className="compactionSummary">{summary}</span>
      </button>
      {isOpen && node.summary !== null
        ? <div className="compactionBody"><MarkdownText text={node.summary} labels={MARKDOWN_LABELS} /></div>
        : null}
    </div>
  )
}

/** The model-retry row (the dsh `ModelRetryItem`): the scheduled/started/
 * cancelled status with the retry count, plus the delay and failure detail. */
function ModelRetryRow({ node }: { readonly node: Extract<TimelineNode, { kind: 'model-retry' }> }): JSX.Element {
  const active = node.retryState === 'scheduled'
  const statusLabel = active
    ? CHAT_LABELS.retryActive
    : node.retryState === 'cancelled' ? CHAT_LABELS.retryCancelled : CHAT_LABELS.retryStarted
  const maximum = node.maximum === '∞' ? '∞' : node.maximum
  const status = `${statusLabel}（${String(node.retry)}/${String(maximum)}） · ${String(Math.max(1, Math.ceil(node.delayMs / 1000)))}s`
  return (
    <div className="flowItem modelRetryRow" data-active={active || undefined}>
      <div className="modelRetryStatus" role="status">{status}</div>
      <div className="modelRetryDetails">
        <div><span className="modelRetryDetailLabel">{CHAT_LABELS.retryDelay}</span>{`${String(Math.round(node.delayMs))}ms`}</div>
        <div><span className="modelRetryDetailLabel">{CHAT_LABELS.retryFailure}</span>{node.failure}</div>
      </div>
    </div>
  )
}

/** The turn-error row (the dsh `TurnErrorItem`): a stopped/error title, the
 * failure message, and the code badge. */
function TurnErrorRow({ node }: { readonly node: Extract<TimelineNode, { kind: 'turn-error' }> }): JSX.Element {
  const title = node.code === 'ACCOUNT_SIGNED_OUT' || node.code === 'INTERRUPTED' ? CHAT_LABELS.taskStopped : CHAT_LABELS.turnError
  const message = (() => {
    switch (node.code) {
      case 'ACCOUNT_SIGNED_OUT': return CHAT_LABELS.failureAccountSignedOut
      case 'INTERRUPTED': return CHAT_LABELS.failureInterrupted
      case 'AUTH': return CHAT_LABELS.failureAuth
      case 'QUOTA': case 'ACCOUNT_QUOTA': return CHAT_LABELS.failureQuota
      default: return node.message
    }
  })()
  return (
    <div className="flowItem turnErrorRow" role="status">
      <span className="stateDot stateDotError turnErrorDot" aria-hidden="true" />
      <div className="turnErrorCopy">
        <span className="turnErrorTitle">{title}</span>
        <span className="turnErrorMessage">{message}</span>
      </div>
      {node.code !== undefined && node.code !== 'INTERRUPTED' ? <code className="turnErrorCode">{node.code}</code> : null}
    </div>
  )
}

/** The max-tokens notice (the dsh `TurnMaxTokensItem`). */
function TurnMaxTokensRow(): JSX.Element {
  return (
    <div className="flowItem turnErrorRow" role="status">
      <span className="stateDot stateDotWarning turnErrorDot" aria-hidden="true" />
      <div className="turnErrorCopy">
        <span className="turnErrorTitle">{CHAT_LABELS.maxTokens}</span>
        <span className="turnErrorMessage">{CHAT_LABELS.maxTokensHint}</span>
      </div>
    </div>
  )
}

/** The turn footer (the dsh `TurnTailNodeView`): the branch action and the
 * usage pill. Rendered after a completed turn's answer. The branch action is
 * unavailable (the dsh `branchUnavailable`) when a later chat node exists, so a
 * mid-history turn cannot be mistaken for the fork tail. */
function TurnTailRow({ node, onBranch, branchUnavailable }: {
  readonly node: Extract<TimelineNode, { kind: 'turn-tail' }>
  readonly onBranch: ChatFlowProps['onBranch']
  readonly branchUnavailable: boolean
}): JSX.Element {
  return (
    <div className="flowItem turnTail" data-turn-tail={node.turn}>
      <div className="turnTailActions">
        <div className="iconActions">
          {onBranch === undefined
            ? null
            : (
                <button
                  type="button"
                  className="iconAction"
                  aria-label={CHAT_LABELS.branch}
                  title={branchUnavailable ? CHAT_LABELS.branchUnavailable : CHAT_LABELS.branch}
                  data-unavailable={branchUnavailable ? 'true' : undefined}
                  disabled={branchUnavailable}
                  onClick={branchUnavailable ? undefined : () => { onBranch(node.endSeq) }}
                >
                  <svg width="15" height="15" viewBox="0 0 15 15" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><circle cx="4" cy="3.5" r="1.6" /><circle cx="4" cy="11.5" r="1.6" /><circle cx="11" cy="7.5" r="1.6" /><path d="M4 5.1v4.8M5.6 3.6c3 .3 4 1.3 4 3.9" strokeLinecap="round" /></svg>
                </button>
              )}
          <UsagePill usage={node.usage} />
          <span className="iconActionTime">{formatMessageClock(node.time)}</span>
        </div>
      </div>
    </div>
  )
}

/** One tool-call card (the dsh `ToolCallTree` port): the keyed toolview for the
 * call's wire name, with its dispatched child calls nested underneath. */
function ToolNodeRow({ node, cwd, loadImage, inspectCall, history, hasMore }: {
  readonly node: Extract<TimelineNode, { kind: 'tool' }>
  readonly cwd: string | undefined
  readonly loadImage: ChatFlowProps['loadImage']
  readonly inspectCall: ChatFlowProps['onInspectCall']
  readonly history: ReturnType<typeof todoHistoryOf>
  readonly hasMore: boolean
}): JSX.Element {
  return (
    <div className="flowItem toolRoot">
      <ToolCard
        block={node.block}
        chrome={{
          cwd,
          inspectCall,
          useTodoHistory: selector => selector(history),
          hasMore,
          resolveImage: loadImage === undefined
            ? undefined
            : (attachment) => loadImage(attachment),
        }}
      />
    </div>
  )
}

/** The unknown-surface row (the dsh `UnknownNodeView`). */
function UnknownRow({ node }: { readonly node: Extract<TimelineNode, { kind: 'unknown' }> }): JSX.Element {
  return (
    <div className="flowItem contextRow">
      <JsonBlock label={label(CHAT_LABELS.unknownSurface, { type: node.typeName })} payload={node.payload} truncatedLabel={(total) => label(CHAT_LABELS.jsonTruncated, { total })} />
    </div>
  )
}

/** Render one node to its row body. */
function renderNode(node: ChatTimelineNode, ctx: {
  readonly actions: MessageActions | undefined
  readonly loadImage: ChatFlowProps['loadImage']
  readonly cwd: ChatFlowProps['cwd']
  readonly onBranch: ChatFlowProps['onBranch']
  readonly onInspectCall: ChatFlowProps['onInspectCall']
  readonly openFile: ChatFlowProps['onOpenFile']
  readonly producedPaths: readonly string[] | undefined
  readonly history: ReturnType<typeof todoHistoryOf>
  readonly hasMore: boolean
  readonly isClosingAnswer: boolean
  readonly hideReasoning: boolean
  readonly branchUnavailable: boolean
  readonly processOpen: boolean
  readonly setProcessOpen: (open: boolean) => void
  readonly previewReasoning: boolean
  readonly onOpenWorkflowMember: ChatFlowProps['onOpenWorkflowMember']
  readonly workflowMemberAvailable: ChatFlowProps['workflowMemberAvailable']
}): JSX.Element {
  switch (node.kind) {
    case 'user': return <UserBubble text={node.text} time={node.time} variant="user" actions={ctx.actions} />
    case 'steering': return <UserBubble text={node.text} time={node.time} variant="steering" actions={ctx.actions} />
    case 'context': return <ContextRow node={node} />
    case 'turn-trigger': return <TurnTriggerRow node={node} />
    case 'system-prompt': return <SystemPromptRow node={node} />
    case 'assistant-step':
      return <AssistantStepRow node={node} actions={ctx.actions} loadImage={ctx.loadImage} showActions={ctx.isClosingAnswer} hideReasoning={ctx.hideReasoning} openFile={ctx.openFile} producedPaths={ctx.producedPaths} previewReasoning={ctx.previewReasoning} />
    case 'tool': return <ToolNodeRow node={node} cwd={ctx.cwd} loadImage={ctx.loadImage} inspectCall={ctx.onInspectCall} history={ctx.history} hasMore={ctx.hasMore} />
    case 'command': return <CommandRow node={node} />
    case 'manual-compaction': return <CompactionRow node={node} />
    case 'compaction': return <CompactionRow node={node} />
    case 'model-retry': return <ModelRetryRow node={node} />
    case 'turn-error': return <TurnErrorRow node={node} />
    case 'turn-max-tokens': return <TurnMaxTokensRow />
    case 'turn-process': return <TurnProcessRow node={node} open={ctx.processOpen} setOpen={ctx.setProcessOpen} />
    case 'turn-tail': return <TurnTailRow node={node} onBranch={ctx.onBranch} branchUnavailable={ctx.branchUnavailable} />
    case 'workflow-run':
      return (
        <WorkflowRunRow
          data={node.data}
          isMemberNavigable={(member) => member.status === 'running'
            && ctx.workflowMemberAvailable?.(member.childId) === true}
          onOpenMember={ctx.onOpenWorkflowMember}
        />
      )
    case 'unknown': return <UnknownRow node={node} />
  }
}

/** The streaming shimmer line: shown while an attempt is live and has no
 * renderable text yet (the dsh RunningStatus; an assistant step that is already
 * painting text stands in for it). */
function RunningRow({ frames }: { readonly frames: ChatFlowProps['timeline']['assistant'] }): JSX.Element | null {
  if (frames.length === 0) return null
  const last = frames[frames.length - 1]
  // The attempt ended (or never started): no running indicator.
  if (last.type === 'end' || last.attemptId === undefined) return null
  // A text/reasoning delta means the running assistant step is already painting
  // content, so the shimmer would be redundant. A `start` frame (model latency)
  // or a non-content chunk keeps it.
  if (last.type === 'chunk') {
    const chunk = last.chunk
    const kind = typeof chunk === 'object' && chunk !== null && !Array.isArray(chunk)
      && typeof (chunk as Record<string, unknown>).type === 'string'
      ? (chunk as Record<string, unknown>).type as string
      : ''
    if (kind === 'text-delta' || kind === 'reasoning-delta') return null
  }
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
function TerminalRow({ terminal }: { readonly terminal: ChatFlowProps['timeline']['terminal'] }): JSX.Element | null {
  if (terminal === undefined || terminal.error === undefined) return null
  return (
    <div className="flowItem">
      <div className="searchStatus">{terminal.error}</div>
    </div>
  )
}

/**
 * Whether a node contributes a visible Chat row (the dsh `isVisibleChatNode`,
 * `ui-chat/src/client/contract/chat-visibility.ts`). System prompts, ordinary
 * injected context, and the `permission` command render no Chat row: they are
 * model-facing material the reader does not follow turn by turn. Only a
 * context whose blocks change the tool set (`tool-addition`/`tool-removal`)
 * keeps its notice row. The Trajectory ledger still carries every one of these
 * nodes, so nothing leaves the log — only the transcript.
 * @param node - one derived transcript row's node.
 * @returns whether the Chat flow renders it.
 */
function visibleInChat(node: ChatTimelineNode): boolean {
  if (node.kind === 'system-prompt') return false
  if (node.kind === 'context') {
    return node.content.some((block) => {
      const type = (block as { type?: unknown } | null)?.type
      return type === 'tool-addition' || type === 'tool-removal'
    })
  }
  if (node.kind === 'command') return node.name !== 'permission'
  return true
}

/** The chat flow column. */
export const ChatFlow = memo(function ChatFlow(props: ChatFlowProps): JSX.Element {
  const preferences = useChatPreferences()
  const history = useMemo(() => todoHistoryOf(props.timeline.events), [props.timeline.events])
  const workflowRows = useMemo(
    () => deriveWorkflowRunRows(props.timeline.events),
    [props.timeline.events],
  )
  const rows: readonly ChatTimelineRow[] = mergeWorkflowTimelineRows(
    deriveTimeline(props.timeline.events, props.timeline.assistant),
    workflowRows,
  ).filter((row) => visibleInChat(row.node))
  // Per-turn process open state. A foldable turn starts collapsed (absent from
  // the set); the controller toggles it. A stopped/failed/open-conflict turn is
  // not collapseable, so its state is never consulted.
  const [openTurns, setOpenTurns] = useState<ReadonlySet<number>>(new Set())
  const setProcessOpen = (turn: number, open: boolean): void => {
    setOpenTurns((current) => {
      const next = new Set(current)
      if (open) next.add(turn)
      else next.delete(turn)
      return next
    })
  }
  // The foldable turns in this list (those whose controller may hide members).
  const foldableTurns = new Set<number>()
  // The closing answer step of each turn owns the per-message action row.
  const closingAnswers = new Set<string>()
  const lastAssistantByTurn = new Map<number, string>()
  for (const row of rows) {
    if (row.node.kind === 'turn-process' && row.node.collapseable && row.turn !== undefined) {
      foldableTurns.add(row.turn)
    }
    // The closing answer is the derivation's non-process assistant step of the
    // turn (it excluded tool-bearing steps), not merely the last step.
    if (row.node.kind === 'assistant-step' && row.turn !== undefined && row.fold === 'none') {
      lastAssistantByTurn.set(row.turn, row.node.key)
    }
  }
  for (const key of lastAssistantByTurn.values()) closingAnswers.add(key)
  const completed = new Map<number, number>()
  for (const row of rows) {
    if (row.turn !== undefined && (row.node.kind === 'turn-tail' || (row.node.kind === 'turn-process' && (row.node.stopped || row.node.failed)))) completed.set(row.turn, row.node.seq)
  }
  for (const turn of foldableTurns) {
    const endSeq = completed.get(turn)
    if (endSeq === undefined || !shouldFoldTurn(preferences, foldableTurns.has(turn), rows.some(row =>
      row.turn !== undefined && row.turn > turn && (row.node.kind === 'user' || row.node.kind === 'steering' || row.node.kind === 'turn-trigger') && row.node.seq > endSeq))) {
      foldableTurns.delete(turn)
    }
  }

  // The reading anchor across head insertions (the dsh `use-chat-navigation`
  // `beginPreserving` seat contract): when a load-earlier page inserts rows
  // above the column head, the first rendered row jumps down by the inserted
  // height while the scroll position stays — native scroll anchoring does
  // not compensate an insertion at the viewport's very head. Capture the
  // head row's viewport offset after each commit; when the next commit
  // pushes that same element down, restore it. The scroller is the nearest
  // ancestor that actually overflows (fr embeds the flow in the page-level
  // conversation scroller, not the dsh standalone one), and the adjust is
  // skipped while the view follows the tail (`data-chat-following-tail`):
  // the tail pin owns the scroll there.
  const columnRef = useRef<HTMLDivElement | null>(null)
  const headAnchorRef = useRef<{ el: Element, top: number } | null>(null)
  useLayoutEffect(() => {
    const column = columnRef.current
    if (column === null) return
    const root = column.closest('.chatRoot')
    const anchor = headAnchorRef.current
    if (anchor !== null && anchor.el.isConnected && !root?.hasAttribute('data-chat-following-tail')) {
      const delta = anchor.el.getBoundingClientRect().top - anchor.top
      if (delta > 1 || delta < -1) {
        let scroller: Element | null = column.parentElement
        while (scroller !== null) {
          const overflowing = getComputedStyle(scroller).overflowY
          if ((overflowing === 'auto' || overflowing === 'scroll') && scroller.scrollHeight > scroller.clientHeight) break
          scroller = scroller.parentElement
        }
        if (scroller !== null) scroller.scrollTop += delta
      }
    }
    // The measured head is the first flow row — past the load-earlier seat,
    // which mounts and unmounts with `hasMore` and would otherwise anchor
    // the reading position to a control that comes and goes.
    const seat = column.querySelector('.chatOlder')
    const head = (seat?.nextElementSibling ?? column.firstElementChild)
    headAnchorRef.current = head === null ? null : { el: head, top: head.getBoundingClientRect().top }
  })

  return (
    <div className="chatRoot">
      <div className="chatScroll">
        <div className="chatColumn" data-chat-flow="" ref={columnRef}>
          {props.timeline.hasMore && props.onLoadEarlier !== undefined && (
            <div className="chatOlder">
              <button
                type="button"
                disabled={props.loadEarlierPending === true}
                onClick={() => { props.onLoadEarlier?.() }}
              >
                {props.loadEarlierPending === true ? label(CHAT_LABELS.loading) : label(CHAT_LABELS.loadOlder)}
              </button>
            </div>
          )}
          {rows.map((row) => {
            const node = row.node
            // A foldable, collapsed turn hides its `process` rows.
            if (row.fold === 'process' && row.turn !== undefined
              && foldableTurns.has(row.turn) && !openTurns.has(row.turn)) {
              return <Fragment key={node.key} />
            }
            return (
              <Fragment key={node.key}>
                {renderNode(node, {
                  actions: props.actions,
                  loadImage: props.loadImage,
                  cwd: props.cwd,
                  onBranch: props.onBranch,
                  onInspectCall: props.onInspectCall,
                  openFile: props.onOpenFile,
                  producedPaths: row.turn === undefined ? undefined : props.turnProducedPaths?.get(row.turn),
                  history,
                  hasMore: props.timeline.hasMore,
                  isClosingAnswer: closingAnswers.has(node.key),
                  hideReasoning: row.turn !== undefined && foldableTurns.has(row.turn)
                    && !openTurns.has(row.turn) && closingAnswers.has(node.key),
                  branchUnavailable: rows.some((later) => later.node.seq > node.seq),
                  processOpen: row.turn !== undefined && openTurns.has(row.turn),
                  previewReasoning: preferences.transcriptView !== 'compact',
                  setProcessOpen: (open) => { if (row.turn !== undefined) setProcessOpen(row.turn, open) },
                  onOpenWorkflowMember: props.onOpenWorkflowMember,
                  workflowMemberAvailable: props.workflowMemberAvailable,
                })}
                {node.kind === 'turn-tail' && props.turnFoot !== undefined
                  ? props.turnFoot(node.turn)
                  : null}
              </Fragment>
            )
          })}
          <RunningRow frames={props.timeline.assistant} />
          <TerminalRow terminal={props.timeline.terminal} />
        </div>
        <div className="turnSpacer" data-chat-turn-spacer aria-hidden="true" />
      </div>
    </div>
  )
})
