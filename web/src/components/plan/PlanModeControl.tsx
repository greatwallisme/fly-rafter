/** Plan-mode status over the host-computed `plan` projection (the dsh
 * `ui-plan/src/client/PlanModeControl.tsx` port).
 *
 * The chip renders only while the effective target is plan mode
 * (`pending ? !active : active` — a folded host value, not client optimism)
 * and executes /plan off. `undefined` (capability absent — no projection value
 * has landed) renders nothing. */

import { useEffect, useRef, useState } from 'react'
import {
  IconCloseCircleFillRegular, IconPlanOutlineRegular,
} from '../ui-primitives/index.ts'
import css from './PlanModeControl.module.css'

/** The plan chip's copy dictionary (the dsh `plan` namespace zh arm). */
export const planZh = {
  'chip.label': '计划',
  'preview.title': '计划',
  'preview.document': '计划 · Markdown',
  'preview.open': '在侧边栏打开计划',
  'preview.loading': '正在读取计划…',
  'preview.failed': '无法读取计划',
  'preview.unavailable': '计划预览不可用',
  'chip.on.aria': '计划模式已开启，按下关闭',
  'chip.on.title': '计划模式已开启 — 点击关闭（/plan off）',
  'chip.exitFailed': '退出计划模式失败',
} as const

export type PlanKey = keyof typeof planZh

/** The plan chip's props (the dsh `PropsRuntime<'conversation.input.plan'>`
 * runtime share + injected exit + locale seat). */
export interface PlanChipProps {
  /** The session's `plan` client-view value (`{active,pending}` or undefined). */
  readonly plan: { readonly active: boolean; readonly pending: boolean } | undefined
  /** The composer's lock (a pending prompt disables the exit). */
  readonly locked?: boolean
  /** The chip's exit face; null admits the exit, a failure line says why not. */
  readonly exitPlanMode: () => Promise<string | null>
  readonly t?: (key: PlanKey) => string
}

function planT(key: PlanKey): string {
  return planZh[key]
}

/** Plan-mode status over the host-computed `plan` projection. */
export function PlanChip({ plan, locked, exitPlanMode, t = planT }: PlanChipProps): JSX.Element | null {
  const [leaving, setLeaving] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const aliveRef = useRef(true)

  useEffect(() => {
    aliveRef.current = true
    return () => {
      aliveRef.current = false
    }
  }, [])

  if (plan === undefined) return null
  const target = plan.pending ? !plan.active : plan.active
  if (!target) return null

  const off = (): void => {
    // No leaving/locked guard: both disable the button, so no click arrives.
    setLeaving(true)
    setError(null)
    void exitPlanMode().then((failure) => {
      if (!aliveRef.current) return
      setLeaving(false)
      setError(failure)
    }, (reason: unknown) => {
      if (!aliveRef.current) return
      setLeaving(false)
      setError(reason instanceof Error ? reason.message : String(reason))
    })
  }

  return (
    <span className={css.wrap}>
      <button
        type="button"
        className={css.chip}
        aria-label={t('chip.on.aria')}
        title={t('chip.on.title')}
        disabled={locked === true || leaving}
        onClick={off}
      >
        <span className={css.glyph} aria-hidden>
          <IconPlanOutlineRegular className={css.restGlyph} size={14} />
          <IconCloseCircleFillRegular className={css.hoverGlyph} size={14} />
        </span>
        {t('chip.label')}
      </button>
      {error !== null && <span className={css.error} role="status" title={error}>{t('chip.exitFailed')}</span>}
    </span>
  )
}