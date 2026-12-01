/** Composer takeover for one pending approval waterfall (the dsh
 * `ui-approval/src/client/ApprovalPanel.tsx` port).
 *
 * The dsh slot machinery is replaced by fr's explicit props: the panel takes
 * the matched pending approval, an optional correlated-detail renderer (the
 * `conversation.approval.detail` slot), and the reason resolver. The keyboard
 * face (Enter allows, Escape rejects, IME composition guarded) is verbatim. */

import { useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from 'react'
import { Button, StateDot } from '../ui-primitives/index.ts'
import type { ApprovalTranslate, PendingApproval } from './locales.ts'
import css from './ApprovalPanel.module.css'

/** The full props of the approval composer takeover. */
export interface ApprovalPanelProps {
  readonly matched: PendingApproval
  /** The optional Tool-owned detail for the correlated call. */
  readonly renderDetail?: (callId: string) => ReactNode
  /** Resolve requester-owned copy in the current UI language. */
  readonly resolveReason: (reason: Readonly<Record<string, string>>) => string
  readonly t: ApprovalTranslate
}

/** Render one pending approval and its optional Tool-owned detail. */
export function ApprovalPanel(props: ApprovalPanelProps): ReactNode {
  const approval = props.matched
  const detail = approval.callId === undefined || props.renderDetail === undefined
    ? null
    : props.renderDetail(approval.callId)
  const reason = approval.displayReason === undefined ? approval.reason : props.resolveReason(approval.displayReason)
  return <ApprovalFlow key={approval.key} pending={approval} reason={reason} detail={detail} t={props.t} />
}

function ApprovalFlow({ pending, reason, detail, t }: {
  pending: PendingApproval
  reason: string | undefined
  detail: ReactNode
  t: ApprovalTranslate
}): ReactNode {
  const [answered, setAnswered] = useState(false)
  const waiting = useRef(false)
  const active = useRef(true)
  const composing = useRef(false)
  const compositionEnded = useRef(false)
  useEffect(() => {
    active.current = true
    return () => { active.current = false }
  }, [])
  const answer = (outcome: 'allowed-once' | 'rejected'): void => {
    if (waiting.current || !pending.answerable) return
    waiting.current = true
    setAnswered(true)
    void pending.answer(outcome).catch(() => {
      if (!active.current || !pending.answerable) return
      waiting.current = false
      setAnswered(false)
    })
  }
  const keydown = (event: KeyboardEvent<HTMLDivElement>): void => {
    const element = event.target as Element
    if (event.defaultPrevented || !event.currentTarget.contains(document.activeElement)
      || element.closest('input, textarea, select, [contenteditable="true"], [contenteditable=""]') !== null) return
    if (event.key !== 'Enter' && event.key !== 'Escape') return
    if (event.key === 'Enter' && element.closest('button, a[href], [role="button"]') !== null) return
    if (event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return
    event.preventDefault()
    event.stopPropagation()
    // keyCode 229 covers engines without isComposing.
    if (event.repeat || composing.current || compositionEnded.current || event.nativeEvent.isComposing || event.keyCode === 229) return
    answer(event.key === 'Enter' ? 'allowed-once' : 'rejected')
  }
  return (
    <div className={css.root} data-approval-key={pending.key} aria-busy={answered}
      onKeyDown={keydown}
      onKeyUpCapture={() => { compositionEnded.current = false }}
      onCompositionStartCapture={() => { composing.current = true }}
      onCompositionEndCapture={() => { composing.current = false; compositionEnded.current = true }}>
      <div className={css.card}>
        <div className={css.strip}><StateDot state={answered ? 'ongoing' : 'warning'} />{t('waiting')}</div>
        <div
          className={css.body}
          data-approval-scroll=""
          tabIndex={0}
          role="group"
          aria-label={t('detail.aria')}
        >
          <div className={css.headline}>{reason ?? t('escalation', { toolName: pending.toolName })}</div>
          {detail !== null && <div className={css.command}>{detail}</div>}
        </div>
        <div className={css.actionRow}>
          <Button variant="outline" className={css.reject} disabled={answered} onClick={() => { answer('rejected') }}>
            {t('reject')}
          </Button>
          <Button variant="primary" disabled={answered} onClick={() => { answer('allowed-once') }}>
            {t('allowOnce')}
          </Button>
        </div>
      </div>
    </div>
  )
}