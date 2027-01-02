/**
 * The Session recovery card: asks which interrupted Sessions to continue,
 * then shows their progress and each unclosed report of an earlier restart
 * (ported from the dsh reference `session-auto-resume/src/client/RecoveryCard.tsx`).
 */

import { useCallback, useEffect, useRef, useState, type JSX, type ReactNode, type RefObject } from 'react'
import clsx from 'clsx'
import { Button, Checkbox, StateDot, type StateDotState } from '../ui-primitives/index.ts'
import { useLocale, useTranslate } from '../../i18n/locale.ts'
import {
  autoResumeT,
  NS,
  type RecoveryTranslate,
} from './locales.ts'
import type {
  SessionAutoResumeDecision,
  SessionAutoResumeEarlierRun,
  SessionAutoResumeItem,
  SessionAutoResumeReportItem,
  SessionAutoResumeStatus,
  SessionAutoResumeView,
} from '../../api/session-auto-resume.ts'
import css from './RecoveryCard.module.css'

/** Props of the recovery card: the latest Host view, the decision callback,
 * and the Session navigation callback. */
export interface RecoveryCardProps {
  /** The latest Host view, or null while no stream delivers one. */
  readonly view: SessionAutoResumeView | null
  /** Send one decision; the next view frame shows its effect. */
  readonly decide: (decision: SessionAutoResumeDecision) => Promise<boolean>
  /** Show one listed Session. */
  readonly openSession: (sessionId: string) => void
}

type Translate = RecoveryTranslate
type ListedItem = SessionAutoResumeItem | SessionAutoResumeReportItem

// Lists show only queued, resuming, and settled items; the other states map for completeness.
const DOT: Record<SessionAutoResumeStatus, StateDotState> = {
  'awaiting-decision': 'idle',
  'queued': 'idle',
  'resuming': 'ongoing',
  'resumed': 'done',
  'failed': 'error',
}

const REASONS: ReadonlySet<string> = new Set([
  'session/agent-busy',
  'session/writer-held',
  'SESSION_AUTO_RESUME_UNFLUSHED',
])

/** Localized reason of a failure or an unsaved continuation message, or
 * undefined when the item has none. */
export function recoveryReason(item: ListedItem, t: Translate = autoResumeT): string | undefined {
  const code = item.errorCode
  if (code !== undefined && REASONS.has(code)) {
    return t(`failure.${code}` as Parameters<Translate>[0])
  }
  return item.status === 'failed' ? t('failure.other', { message: item.error ?? '' }) : undefined
}

/** Heading of a progress list: running count, or the settled summary. */
export function recoverySummary(items: readonly ListedItem[], t: Translate = autoResumeT): string {
  const resumed = items.filter(item => item.status === 'resumed').length
  const failed = items.filter(item => item.status === 'failed').length
  if (resumed + failed < items.length) {
    return t('progress.running', { done: resumed + failed, total: items.length })
  }
  if (failed > 0) return t('progress.partial', { resumed, failed, total: items.length })
  return t(resumed === 1 ? 'progress.done.one' : 'progress.done.other', { count: resumed })
}

function labelOf(item: ListedItem, t: Translate): string {
  return item.title ?? t('session.untitled')
}

function Rows({ items, prefix, t, openSession }: {
  readonly items: readonly ListedItem[]
  readonly prefix: string
  readonly t: Translate
  readonly openSession: (sessionId: string) => void
}): ReactNode {
  return (
    <ul className={css.list}>
      {items.map((item) => {
        const name = labelOf(item, t)
        const reasonId = `session-auto-resume-${prefix}-${item.sessionId}`
        const reason = recoveryReason(item, t)
        return (
          <li key={item.sessionId}>
            <div className={css.row}>
              <StateDot state={DOT[item.status]} className={css.dot} />
              <button
                type="button"
                className={css.title}
                title={name}
                aria-label={t('session.open', { title: name })}
                aria-describedby={reason === undefined ? undefined : reasonId}
                onClick={() => { openSession(item.sessionId) }}
              >
                {name}
              </button>
              <span className={clsx(css.status, item.status === 'failed' && css.failed)}>
                {t(`status.${item.status}` as Parameters<Translate>[0])}
              </span>
            </div>
            {reason !== undefined && <p className={css.reason} id={reasonId}>{reason}</p>}
          </li>
        )
      })}
    </ul>
  )
}

type Send = (decision: SessionAutoResumeDecision) => void

/** One native select-all checkbox with the mixed (indeterminate) state. */
function SelectAllCheckbox({ checked, indeterminate, onChange, label }: {
  readonly checked: boolean
  readonly indeterminate: boolean
  readonly onChange: (next: boolean) => void
  readonly label: string
}): ReactNode {
  const input = useRef<HTMLInputElement>(null)
  useEffect(() => {
    if (input.current !== null) input.current.indeterminate = indeterminate
  }, [indeterminate])
  return (
    <label className={css.check}>
      <input
        ref={input}
        type="checkbox"
        checked={checked}
        onChange={(event) => { onChange(event.target.checked) }}
      />
      <span>{label}</span>
    </label>
  )
}

/** One undecided Session with its own selection checkbox. */
function AwaitingRow({ item, checked, onToggle, t }: {
  readonly item: SessionAutoResumeItem
  readonly checked: boolean
  readonly onToggle: (sessionId: string, checked: boolean) => void
  readonly t: Translate
}): ReactNode {
  const change = useCallback((next: boolean): void => { onToggle(item.sessionId, next) }, [onToggle, item.sessionId])
  return (
    <li className={css.row}>
      <Checkbox className={css.check} label={labelOf(item, t)} title={labelOf(item, t)} checked={checked} onChange={change} />
    </li>
  )
}

/** The question: which undecided Sessions to continue. Owns the unchecked
 * set, which a refused decision keeps for a retry. */
function AskSection({ awaiting, previousRun, selectionLimit, pending, send, t }: {
  readonly awaiting: readonly SessionAutoResumeItem[]
  readonly previousRun: SessionAutoResumeView['previousRun']
  readonly selectionLimit: number
  readonly pending: boolean
  readonly send: Send
  readonly t: Translate
}): ReactNode {
  const [excluded, setExcluded] = useState<ReadonlySet<string>>(() => new Set())
  // Above the Host's limit the user decides for all undecided Sessions at once.
  const bulk = awaiting.length > selectionLimit
  const selected = awaiting.filter(item => !excluded.has(item.sessionId)).map(item => item.sessionId)
  const toggle = useCallback((sessionId: string, checked: boolean): void => {
    setExcluded((current) => {
      const next = new Set(current)
      if (checked) next.delete(sessionId)
      else next.add(sessionId)
      return next
    })
  }, [])
  const selectAll = useCallback((checked: boolean): void => {
    setExcluded(checked ? new Set() : new Set(awaiting.map(item => item.sessionId)))
  }, [awaiting])
  const dismiss = useCallback((): void => {
    send({ resume: [], dismiss: awaiting.map(item => item.sessionId) })
  }, [send, awaiting])
  const resumeAll = useCallback((): void => {
    send({ resume: awaiting.map(item => item.sessionId), dismiss: [] })
  }, [send, awaiting])
  const resumeSelected = useCallback((): void => {
    send({
      resume: awaiting.filter(item => !excluded.has(item.sessionId)).map(item => item.sessionId),
      dismiss: awaiting.filter(item => excluded.has(item.sessionId)).map(item => item.sessionId),
    })
  }, [send, awaiting, excluded])
  const heading = t(awaiting.length === 1 ? 'ask.heading.one' : 'ask.heading.other', { count: awaiting.length })
  return (
    <div className={css.section}>
      <h2 className={css.heading}>{heading}</h2>
      <p className={css.hint}>{t(previousRun === 'settled' ? 'ask.hint.settled' : 'ask.hint.unsettled')}</p>
      {bulk && <p className={css.hint}>{t('ask.bulkHint')}</p>}
      {!bulk && (
        <>
          {awaiting.length > 1 && (
            <SelectAllCheckbox
              label={t('ask.selectAll')}
              checked={selected.length === awaiting.length}
              indeterminate={selected.length > 0 && selected.length < awaiting.length}
              onChange={selectAll}
            />
          )}
          <ul className={css.list}>
            {awaiting.map(item => (
              <AwaitingRow key={item.sessionId} item={item} checked={!excluded.has(item.sessionId)} onToggle={toggle} t={t} />
            ))}
          </ul>
        </>
      )}
      <div className={css.actions}>
        <Button size="sm" disabled={pending} onClick={dismiss}>{t('ask.dismiss')}</Button>
        {bulk && <Button size="sm" variant="primary" disabled={pending} onClick={resumeAll}>{t('ask.resumeAll')}</Button>}
        {!bulk && (
          <Button size="sm" variant="primary" disabled={pending || selected.length === 0} onClick={resumeSelected}>
            {t('ask.resume', { count: selected.length })}
          </Button>
        )}
      </div>
    </div>
  )
}

/** This run's progress: a heading the card focuses after a decision, a bar
 * while Sessions continue, and the rows. */
function ProgressSection({ progress, heading, headingRef, pending, send, openSession, t }: {
  readonly progress: readonly SessionAutoResumeItem[]
  readonly heading: string
  readonly headingRef: RefObject<HTMLHeadingElement>
  readonly pending: boolean
  readonly send: Send
  readonly openSession: (sessionId: string) => void
  readonly t: Translate
}): ReactNode {
  const done = progress.filter(item => item.status === 'resumed' || item.status === 'failed').length
  const close = useCallback((): void => {
    send({ resume: [], dismiss: progress.map(item => item.sessionId) })
  }, [send, progress])
  return (
    <div className={css.section}>
      <div className={css.header}>
        <h2 ref={headingRef} tabIndex={-1} className={css.heading}>{heading}</h2>
        {done === progress.length && <Button size="sm" disabled={pending} onClick={close}>{t('progress.close')}</Button>}
      </div>
      {done < progress.length && (
        <div
          className={css.track}
          role="progressbar"
          aria-label={heading}
          aria-valuemin={0}
          aria-valuemax={progress.length}
          aria-valuenow={done}
        >
          <div className={css.fill} style={{ width: `${String(done / progress.length * 100)}%` }} />
        </div>
      )}
      <Rows items={progress} prefix="current" t={t} openSession={openSession} />
    </div>
  )
}

/** One unclosed report of an earlier restart, with its own Close. */
function EarlierRun({ run, dateFormat, pending, send, openSession, t }: {
  readonly run: SessionAutoResumeEarlierRun
  readonly dateFormat: Intl.DateTimeFormat
  readonly pending: boolean
  readonly send: Send
  readonly openSession: (sessionId: string) => void
  readonly t: Translate
}): ReactNode {
  const close = useCallback((): void => {
    send({ resume: [], dismiss: [], acknowledge: [run.runId] })
  }, [send, run.runId])
  return (
    <div className={css.run}>
      <div className={css.header}>
        <h2 className={css.heading}>{t('earlier.title', { time: dateFormat.format(run.startedAt) })}</h2>
        <Button size="sm" disabled={pending} onClick={close}>{t('progress.close')}</Button>
      </div>
      <p className={css.hint}>{recoverySummary(run.items, t)}</p>
      <Rows items={run.items} prefix={run.runId} t={t} openSession={openSession} />
    </div>
  )
}

/** Render the recovery card for the latest Host view. */
export function RecoveryCard({ view, decide, openSession }: RecoveryCardProps): JSX.Element | null {
  const t = useTranslate(NS) as Translate
  const language = useLocale()
  const [sentFrom, setSentFrom] = useState<SessionAutoResumeView | null>(null)
  const panel = useRef<HTMLElement>(null)
  const progressHeading = useRef<HTMLHeadingElement>(null)
  // After a decision, focus follows the frame that shows its effect, because the pressed control may be gone.
  const focusAfter = useRef<SessionAutoResumeView | null>(null)
  useEffect(() => {
    if (focusAfter.current === null || focusAfter.current === view) return
    focusAfter.current = null
    const target = progressHeading.current ?? panel.current
    target?.focus()
  })
  const send = useCallback((decision: SessionAutoResumeDecision): void => {
    setSentFrom(view)
    focusAfter.current = view
    void decide(decision).then((accepted) => {
      if (accepted) return
      focusAfter.current = null
      setSentFrom(null)
    })
  }, [view, decide])
  if (view === null || (view.items.length === 0 && view.earlierRuns.length === 0)) return null
  const pending = sentFrom === view
  const awaiting = view.items.filter(item => item.status === 'awaiting-decision')
  const progress = view.items.filter(item => item.status !== 'awaiting-decision')
  const progressText = recoverySummary(progress, t)
  const askText = t(awaiting.length === 1 ? 'ask.heading.one' : 'ask.heading.other', { count: awaiting.length })
  // The one live region repeats the most recent change: progress, then the question.
  let announced = ''
  if (progress.length > 0) announced = progressText
  else if (awaiting.length > 0) announced = askText
  const dateFormat = new Intl.DateTimeFormat(language === 'zh' ? 'zh-CN' : language, { dateStyle: 'medium', timeStyle: 'short' })
  return (
    <section ref={panel} tabIndex={-1} className={css.panel} aria-label={t('panel.label')}>
      <span className={css.visuallyHidden} role="status">{announced}</span>
      {awaiting.length > 0 && (
        <AskSection
          awaiting={awaiting}
          previousRun={view.previousRun}
          selectionLimit={view.selectionLimit}
          pending={pending}
          send={send}
          t={t}
        />
      )}
      {progress.length > 0 && (
        <ProgressSection
          progress={progress}
          heading={progressText}
          headingRef={progressHeading}
          pending={pending}
          send={send}
          openSession={openSession}
          t={t}
        />
      )}
      {view.earlierRuns.length > 0 && (
        <div className={clsx(css.section, css.earlier)}>
          {view.earlierRuns.map(run => (
            <EarlierRun
              key={run.runId}
              run={run}
              dateFormat={dateFormat}
              pending={pending}
              send={send}
              openSession={openSession}
              t={t}
            />
          ))}
        </div>
      )}
    </section>
  )
}
