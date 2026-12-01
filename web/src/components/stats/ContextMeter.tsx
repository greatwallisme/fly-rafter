/** Composer context-occupancy meter (the dsh
 * `ui-conversation/src/client/skeleton/ContextMeter.tsx` port): a ring and
 * percentage below the card fed by the `contextPressure` projection, with a
 * click-open panel of the heuristic `contextBreakdown` composition (system
 * prompt, tools, conversation). Renders nothing until a provider reports both
 * pressure and a route capacity. */

import { useEffect, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { useAnchoredPosition, Tooltip } from '../ui-primitives/index.ts'
import { useDismissOnOutsidePointer } from '../ui-primitives/useDismissOnOutsidePointer.ts'
import { contextOccupancy } from './context-occupancy.ts'
import { formatTokens } from './stat-format.ts'
import { statsT } from './locales.ts'
import css from './ContextMeter.module.css'

const RADIUS = 5.5
const CIRCUMFERENCE = 2 * Math.PI * RADIUS
/** Marker the localized occupancy sentence is split on. */
const READING_SLOT = '\u0000'

/** The `contextBreakdown` projection view crop (fr-token-meter). */
export interface ContextBreakdownValue {
  readonly systemTokens: number
  readonly toolsTokens: number
  readonly messageTokens: number
}

const ROWS = [
  { key: 'systemTokens', label: 'context.system', color: css.colorSystem },
  { key: 'toolsTokens', label: 'context.tools', color: css.colorTools },
  { key: 'messageTokens', label: 'context.messages', color: css.colorMessages },
] as const

const t = statsT

export interface ContextMeterProps {
  /** The `contextPressure` projection value (absent while unserved). */
  readonly pressure: { readonly projectedTokens?: number; readonly pressureTokens?: number; readonly contextWindow?: number } | undefined
  /** The `contextBreakdown` projection value (absent while unserved). */
  readonly breakdown: ContextBreakdownValue | undefined
}

export function ContextMeter({ pressure, breakdown }: ContextMeterProps): JSX.Element | null {
  const [open, setOpen] = useState(false)
  const rootRef = useRef<HTMLSpanElement | null>(null)
  const panelRef = useRef<HTMLDivElement | null>(null)
  const context = contextOccupancy(pressure)
  const available = context !== null
  const position = useAnchoredPosition({
    open: open && available,
    anchorRef: rootRef,
    panelRef,
    side: 'top',
    gap: 8,
    margin: 12,
  })
  useDismissOnOutsidePointer(rootRef, open && available, setOpen, panelRef)

  useEffect(() => {
    if (!available && open) setOpen(false)
  }, [available, open])

  useEffect(() => {
    if (!open || !available) return
    const onKeyDown = (e: KeyboardEvent): void => {
      if (e.key === 'Escape') setOpen(false)
    }
    document.addEventListener('keydown', onKeyDown)
    return () => { document.removeEventListener('keydown', onKeyDown) }
  }, [available, open])

  if (context === null) return null
  const percent = context.percent
  const reading = `${percent}%`
  const [headBefore = '', headAfter = ''] = t('context.aria', { percent: READING_SLOT })
    .split(READING_SLOT)
    .map((part) => part.trim())

  const breakdownTotal = breakdown === undefined
    ? 0
    : breakdown.systemTokens + breakdown.toolsTokens + breakdown.messageTokens
  const parts = breakdown === undefined || breakdownTotal === 0
    ? [{ key: 'total', color: undefined as string | undefined, width: percent }]
    : ROWS.map((row) => ({ key: row.key, color: row.color as string | undefined, width: percent * breakdown[row.key] / breakdownTotal }))
  const segments = parts.filter((part) => part.width > 0)

  return (
    <span ref={rootRef} className={css.root}>
      <Tooltip label={t('context.aria', { percent: reading })} side="top" delayMs={200} disabled={open}>
        <button
          type="button"
          className={css.trigger}
          aria-label={t('context.aria', { percent: reading })}
          aria-haspopup="dialog"
          aria-expanded={open}
          onClick={() => { setOpen(!open) }}
        >
          <svg viewBox="0 0 14 14" width="14" height="14" aria-hidden>
            <circle className={css.track} cx="7" cy="7" r={RADIUS} />
            <circle
              className={css.fill}
              cx="7"
              cy="7"
              r={RADIUS}
              strokeDasharray={`${CIRCUMFERENCE * percent / 100} ${CIRCUMFERENCE}`}
              transform="rotate(-90 7 7)"
            />
          </svg>
          <span>{reading}</span>
        </button>
      </Tooltip>
      {open && createPortal(
        <div
          ref={panelRef}
          className={css.panel}
          style={position ?? { visibility: 'hidden', left: 0, top: 0 }}
          role="dialog"
          aria-label={t('context.used')}
        >
          <div className={css.header}>
            <span className={css.headline}>{headBefore}</span>
            <span className={css.percent}>{reading}</span>
            <span className={css.headline}>{headAfter}</span>
            <span className={css.figures}>
              {`~${formatTokens(context.usedTokens, t)} / ${formatTokens(context.contextWindow, t)}`}
            </span>
          </div>
          <div className={css.bar}>
            {segments.map((segment) => (
              <div
                key={segment.key}
                className={segment.color === undefined ? css.segment : `${css.segment} ${segment.color}`}
                style={{ width: `${segment.width}%` }}
              />
            ))}
          </div>
          {breakdown !== undefined && (
            <dl className={css.rows}>
              {ROWS.map((row) => (
                <div key={row.key} className={css.row}>
                  <dt>
                    <span className={`${css.swatch} ${row.color}`} aria-hidden />
                    {t(row.label)}
                  </dt>
                  <dd>{`~${formatTokens(breakdown[row.key], t)}`}</dd>
                </div>
              ))}
            </dl>
          )}
        </div>,
        document.body,
      )}
    </span>
  )
}

/** Read the `contextPressure` projection value (absent until the provider
 * reports it). */
export function contextPressureOf(value: unknown): ContextMeterProps['pressure'] {
  if (typeof value !== 'object' || value === null) return undefined
  const record = value as Record<string, unknown>
  const num = (key: string): number | undefined => {
    const raw = record[key]
    return typeof raw === 'number' && Number.isFinite(raw) ? raw : undefined
  }
  const projected = num('projectedTokens')
  const pressure = num('pressureTokens')
  const window = num('contextWindow')
  if ((projected === undefined && pressure === undefined) || window === undefined) return undefined
  return {
    ...(projected === undefined ? {} : { projectedTokens: projected }),
    ...(pressure === undefined ? {} : { pressureTokens: pressure }),
    contextWindow: window,
  }
}

/** Read the `contextBreakdown` projection value. */
export function contextBreakdownOf(value: unknown): ContextBreakdownValue | undefined {
  if (typeof value !== 'object' || value === null) return undefined
  const record = value as Record<string, unknown>
  const num = (key: string): number | undefined => {
    const raw = record[key]
    return typeof raw === 'number' && Number.isFinite(raw) ? raw : undefined
  }
  const system = num('systemTokens')
  const tools = num('toolsTokens')
  const messages = num('messageTokens')
  if (system === undefined && tools === undefined && messages === undefined) return undefined
  return { systemTokens: system ?? 0, toolsTokens: tools ?? 0, messageTokens: messages ?? 0 }
}