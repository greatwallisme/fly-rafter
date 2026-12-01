/** Composer statistics pills (the dsh `ui-chat/src/client/chat/StatsPills.tsx`
 * port). Each pill is its own composer-dock entry: the Activity pill (turn and
 * step counts + whole-session speed) and the Usage pill (whole-log token total
 * and cache hit). Compact composition keeps speed and cache hit as plain
 * readings; Standard/Detailed add counts, totals, and click-open dialogs.
 *
 * Every displayed figure rides the durable whole-log projection (`sessionStats`
 * / `tokenUsage`) where served; an assembly without the unit falls back to the
 * window-scoped fold `deriveStats` (same field names) only while no projection
 * value is served. */

import { memo, type ReactNode } from 'react'
import { createPortal } from 'react-dom'
import { IconDatabaseOutlineRegular, IconGaugeOutlineRegular } from '../ui-primitives/index.ts'
import { billedInputTokens, cacheHitPercent } from './token-format.ts'
import {
  formatDuration, formatExactTokens, formatTokens, formatTokensPerSecond,
  type WindowStats,
} from './stat-format.ts'
import { MEASURE_STYLE, useStatDialog } from './stat-dialog.ts'
import { statsT } from './locales.ts'
import css from './StatsPills.module.css'
import dialogCss from './stat-dialog.module.css'

export { deriveStats, type WindowStats } from './stat-format.ts'

/** Props shared by every composer stats pill. */
export interface StatPillProps {
  /** The session's `sessionStats` projection value (absent while unserved). */
  readonly sessionStats: WindowStats | undefined
  /** The session's `tokenUsage` projection value (absent while unserved). */
  readonly tokenUsage: TokenUsageValue | undefined
  /** The window-scoped fold, the fallback while the projection is unserved. */
  readonly fallbackStats: WindowStats
  /** The composition mode (`compact` collapses both pills to plain readings). */
  readonly mode: 'compact' | 'standard' | 'detailed'
}

/** The `tokenUsage` projection view crop (fr-token-meter). */
export interface TokenUsageValue {
  readonly uncachedInputTokens: number
  readonly cacheReadTokens: number
  readonly cacheWriteTokens: number
  readonly outputTokens: number
}

type StatId = 'activity' | 'usage'

interface PillContent {
  stat: StatId
  icon: ReactNode
  label: ReactNode
}

const t = statsT

function exactCount(value: number): string {
  return t('message.turnUsage.count', { count: formatExactTokens(value, t) })
}

function joined(first: string, second: string | null): ReactNode {
  if (second === null) return first
  return (
    <>
      {first}
      <span className={css.sep} aria-hidden>·</span>
      {second}
    </>
  )
}

function decodeSpeed(stats: WindowStats): string {
  return t('message.tokensPerSecond', {
    tps: formatTokensPerSecond(stats.decodeTokens / (stats.decodeMs / 1_000)),
  })
}

function PlainPill({ stat, icon, label }: PillContent): JSX.Element {
  return (
    <span className={css.anchor} data-composer-stat={stat}>
      <span className={css.pill}>
        {icon}
        <span className={css.label}>{label}</span>
      </span>
    </span>
  )
}

function DialogPill(props: PillContent & {
  ariaLabel: string
  title: string
  titleValue?: string
  children: ReactNode
}): JSX.Element {
  const { open, setOpen, rootRef, panelRef, pos } = useStatDialog()
  return (
    <span ref={rootRef} className={css.anchor} data-composer-stat={props.stat}>
      <button
        type="button"
        className={css.pill}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-label={props.ariaLabel}
        onClick={() => { setOpen(!open) }}
      >
        {props.icon}
        <span className={css.label}>{props.label}</span>
      </button>
      {open && createPortal(
        <div ref={panelRef} className={dialogCss.panel} role="dialog" aria-label={props.title} style={pos ?? MEASURE_STYLE}>
          <div className={dialogCss.title}>
            <span className={dialogCss.titleLabel}>
              {props.icon}
              {props.title}
            </span>
            {props.titleValue !== undefined && <span className={dialogCss.titleValue}>{props.titleValue}</span>}
          </div>
          <div className={dialogCss.titleRule} aria-hidden />
          {props.children}
        </div>,
        document.body,
      )}
    </span>
  )
}

/** Turn and step counts with whole-session speed, opening the time and speed
 * dialog; Compact keeps only the speed reading. */
export const ActivityPill = memo(function ActivityPill(props: StatPillProps): ReactNode {
  const stats = props.sessionStats ?? props.fallbackStats
  const speed = stats.decodeMs > 0 ? decodeSpeed(stats) : null
  const icon = <IconGaugeOutlineRegular />
  if (props.mode === 'compact') return speed === null ? null : <PlainPill stat="activity" icon={icon} label={speed} />
  if (stats.steps === 0) return null
  const counts = t('stats.counts', { turns: stats.turns, steps: stats.steps })
  const content: PillContent = { stat: 'activity', icon, label: joined(counts, speed) }
  // A window without one timed figure has no dialog rows to show, so the pill
  // stays a plain reading instead of a button opening an empty dialog.
  if (stats.llmMs <= 0 && stats.toolMs <= 0 && stats.ttftSteps <= 0 && speed === null) return <PlainPill {...content} />
  return (
    <DialogPill {...content} ariaLabel={speed === null ? counts : `${counts} · ${speed}`} title={t('stats.dialog.title')}>
      <dl className={dialogCss.details} data-session-stats-details>
        {stats.llmMs > 0 && (<><dt>{t('stats.dialog.llmTime')}</dt><dd>{formatDuration(stats.llmMs, t)}</dd></>)}
        {stats.toolMs > 0 && (<><dt>{t('stats.dialog.toolTime')}</dt><dd>{formatDuration(stats.toolMs, t)}</dd></>)}
        {stats.ttftSteps > 0 && (<><dt>{t('stats.dialog.ttft')}</dt><dd>{formatDuration(stats.ttftMs / stats.ttftSteps, t)}</dd></>)}
        {speed !== null && (<><dt>{t('stats.dialog.speed')}</dt><dd>{speed}</dd></>)}
      </dl>
    </DialogPill>
  )
})

/** Whole-log token total and cache hit; Compact keeps only the cache hit. */
export const UsagePill = memo(function UsagePill(props: StatPillProps): ReactNode {
  const usage = props.tokenUsage
  // Gated on actual token activity: a session whose steps all settled without
  // billing (e.g. every request failed) shows no usage pill.
  if (usage === undefined || (billedInputTokens(usage) === 0 && usage.outputTokens === 0)) return null
  const cacheHit = cacheHitPercent(usage.cacheReadTokens, billedInputTokens(usage))
  const cacheHitText = cacheHit !== null ? t('stats.cacheHit', { percent: cacheHit }) : null
  const icon = <IconDatabaseOutlineRegular />
  if (props.mode === 'compact') {
    return cacheHitText === null ? null : <PlainPill stat="usage" icon={icon} label={cacheHitText} />
  }
  const total = billedInputTokens(usage) + usage.outputTokens
  const totalText = t('message.turnUsage.count', { count: formatTokens(total, t) })
  return (
    <DialogPill
      stat="usage"
      icon={icon}
      label={joined(totalText, cacheHitText)}
      ariaLabel={cacheHitText === null ? totalText : `${totalText} · ${cacheHitText}`}
      title={t('stats.dialog.usageTitle')}
      titleValue={exactCount(total)}
    >
      <dl className={dialogCss.details} data-session-stats-usage>
        {cacheHit !== null && (<><dt>{t('message.turnUsage.cacheHit')}</dt><dd>{`${cacheHit}%`}</dd></>)}
        <dt>{t('message.turnUsage.input')}</dt>
        <dd>{exactCount(usage.uncachedInputTokens)}</dd>
        <dt>{t('message.turnUsage.cacheRead')}</dt>
        <dd>{exactCount(usage.cacheReadTokens)}</dd>
        {usage.cacheWriteTokens !== 0 && (<><dt>{t('message.turnUsage.cacheWrite')}</dt><dd>{exactCount(usage.cacheWriteTokens)}</dd></>)}
        <dt>{t('message.turnUsage.output')}</dt>
        <dd>{exactCount(usage.outputTokens)}</dd>
      </dl>
    </DialogPill>
  )
})

/** The session-stat pills for one composer dock (both pill entries). */
export function SessionStatsPills(props: StatPillProps): ReactNode {
  return (
    <>
      <ActivityPill {...props} />
      <UsagePill {...props} />
    </>
  )
}

/** Read the `tokenUsage` projection value as the pill's token shape. */
export function tokenUsageOf(value: unknown): TokenUsageValue | undefined {
  if (typeof value !== 'object' || value === null) return undefined
  const record = value as Record<string, unknown>
  const num = (key: string): number | undefined => {
    const raw = record[key]
    return typeof raw === 'number' && Number.isFinite(raw) ? raw : undefined
  }
  const uncached = num('uncachedInputTokens')
  const output = num('outputTokens')
  if (uncached === undefined && output === undefined) return undefined
  return {
    uncachedInputTokens: uncached ?? 0,
    cacheReadTokens: num('cacheReadTokens') ?? 0,
    cacheWriteTokens: num('cacheWriteTokens') ?? 0,
    outputTokens: output ?? 0,
  }
}

/** Read the `sessionStats` projection value (the durable whole-log counts and
 * wall times); absent until the unit is served. */
export function sessionStatsOf(value: unknown): WindowStats | undefined {
  if (typeof value !== 'object' || value === null) return undefined
  const record = value as Record<string, unknown>
  const num = (key: string): number | undefined => {
    const raw = record[key]
    return typeof raw === 'number' && Number.isFinite(raw) ? raw : undefined
  }
  const steps = num('steps')
  if (steps === undefined) return undefined
  return {
    turns: num('turns') ?? 0,
    steps,
    llmMs: num('llmMs') ?? 0,
    toolMs: num('toolMs') ?? 0,
    ttftMs: num('ttftMs') ?? 0,
    ttftSteps: num('ttftSteps') ?? 0,
    decodeMs: num('decodeMs') ?? 0,
    decodeTokens: num('decodeTokens') ?? 0,
  }
}